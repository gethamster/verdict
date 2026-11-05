//! Read-only seam over raw OTel tables in ClickHouse (`otel_traces`,
//! `otel_logs`, written by the OTel Collector clickhouse exporter). The service
//! only reads ClickHouse; it never writes there. Dedup happens downstream in
//! the Postgres [`crate::fact::FactStore`], not with read-side `argMax`.

use crate::feed::{PageRow, SpanPosition};
use crate::otlp::{RawEvent, RawSpan};
use crate::StoreError;
use async_trait::async_trait;
use serde_json::Value;
use std::collections::BTreeMap;

/// One span row with its attributes flattened, for [`OtelReader`].
#[derive(Debug, Clone, PartialEq)]
pub struct SpanRow {
    pub trace_id: String,
    pub span_id: String,
    pub span_name: String,
    pub attributes: BTreeMap<String, String>,
}

/// Read-only: implementations must never write to ClickHouse.
#[async_trait]
pub trait OtelReader: Send + Sync + 'static {
    async fn spans_for_thread(&self, thread_id: &str) -> Result<Vec<SpanRow>, StoreError>;
}

/// ClickHouse HTTP reader over the exporter-managed `otel_traces` table.
///
/// `url` is the HTTP endpoint, optionally with `user:pass@` userinfo, e.g.
/// `http://otel:otel@localhost:8123`. `database` defaults to `otel`.
pub struct ClickHouseOtelReader {
    client: reqwest::Client,
    base: String,
    user: Option<String>,
    pass: Option<String>,
    database: String,
    max_span_nanos: i64,
}

/// How long a span may last and still be read, by default: a day.
pub const DEFAULT_MAX_SPAN_NANOS: i64 = 86_400 * 1_000_000_000;

/// Times come back as integer nanoseconds (DateTime64 would serialize as a
/// date string), and resource attributes are read so they can be folded in the
/// same way the OTLP parser folds them. `row_hash` covers every column read,
/// so two versions of one span differ in it.
const SELECT_COLS: &str = "TraceId, SpanId, ParentSpanId, SpanName, ServiceName, \
     toInt64(toUnixTimestamp64Nano(Timestamp)) AS start_nanos, \
     toInt64(toUnixTimestamp64Nano(Timestamp)) + toInt64(Duration) AS end_nanos, \
     ResourceAttributes, SpanAttributes, \
     arrayMap(t -> toInt64(toUnixTimestamp64Nano(t)), Events.Timestamp) AS ev_ts, \
     Events.Name AS ev_name, Events.Attributes AS ev_attrs, \
     cityHash64(ParentSpanId, SpanName, ServiceName, Timestamp, Duration, \
                ResourceAttributes, SpanAttributes, Events.Timestamp, Events.Name, \
                Events.Attributes) AS row_hash";

impl ClickHouseOtelReader {
    /// Build a reader from a `CLICKHOUSE_URL`-style string.
    /// `url` must be `http://` or `https://`. A request that does not connect
    /// in 10 s or finish in 60 s fails as unavailable.
    pub fn from_url(url: &str, database: &str) -> Result<Self, StoreError> {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(StoreError::Internal(
                "the ClickHouse URL must start with http:// or https://".into(),
            ));
        }
        let (base, user, pass) = split_userinfo(url);
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(|e| StoreError::Internal(format!("building the ClickHouse client: {e}")))?;
        Ok(Self {
            client,
            base,
            user,
            pass,
            database: database.to_owned(),
            max_span_nanos: DEFAULT_MAX_SPAN_NANOS,
        })
    }

    /// Spans that lasted up to `nanos` (default a day) are always read; a
    /// longer one may be missed, because each page looks back only this far,
    /// from where it starts, for when spans started.
    pub fn with_max_span(mut self, nanos: i64) -> Self {
        self.max_span_nanos = nanos.max(0);
        self
    }

    /// Check that `otel_traces` can be read, with the columns the reader
    /// selects.
    pub async fn probe(&self) -> Result<(), ProbeError> {
        let sql = format!(
            "SELECT {SELECT_COLS} FROM {}.otel_traces LIMIT 0",
            self.database
        );
        self.query(&sql).await.map(|_| ()).map_err(|f| ProbeError {
            status: match &f {
                Failure::NoAnswer(_) | Failure::BrokenOff(_) => None,
                Failure::Status { status, .. } => Some(*status),
                Failure::Exception { .. } | Failure::NotJson(_) => Some(200),
            },
            code: f.code(),
            message: f.to_string(),
        })
    }

    async fn query_json_each_row(&self, sql: &str) -> Result<Vec<Value>, StoreError> {
        self.query(sql).await.map_err(Failure::into_store_error)
    }

    async fn query(&self, sql: &str) -> Result<Vec<Value>, Failure> {
        let full = format!("{sql} FORMAT JSONEachRow");
        let mut req = self.client.post(&self.base).body(full);
        if let Some(u) = &self.user {
            req = req.basic_auth(u, self.pass.clone());
        }
        let resp = req
            .send()
            .await
            .map_err(|e| Failure::NoAnswer(with_causes(&e)))?;
        let status = resp.status().as_u16();
        let header_code = resp
            .headers()
            .get("x-clickhouse-exception-code")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok());
        let text = resp
            .text()
            .await
            .map_err(|e| Failure::BrokenOff(with_causes(&e)))?;
        if !(200..300).contains(&status) {
            let reason = first_line(&text);
            return Err(Failure::Status {
                status,
                code: header_code.or_else(|| exception_code(&reason)),
                reason,
            });
        }
        json_each_row(&text)
    }

    /// One page of span rows that ended at or after `since_unix_nano`, in
    /// [`SpanPosition`] order (end, trace id, span id, row hash), after the
    /// position `after` when given. Each row is a span, or why it could not
    /// be read, with its position either way, so a bad row is reported and
    /// passed rather than read again forever. May include at-least-once
    /// duplicates; dedup is the [`crate::fact::FactStore`]'s job.
    pub async fn raw_spans_page(
        &self,
        since_unix_nano: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<PageRow>, StoreError> {
        // Every row of this page ends at or after `from`, so a span that
        // lasted up to the longest span read started after `started`. That
        // bound lets ClickHouse skip old parts.
        let from = after.map_or(since_unix_nano, |a| a.end_unix_nano.max(since_unix_nano));
        let started = from.saturating_sub(self.max_span_nanos).max(0);
        let after = match after {
            None => String::new(),
            Some(a) => format!(
                " AND (end_nanos, TraceId, SpanId, row_hash) > ({}, '{}', '{}', {})",
                a.end_unix_nano,
                escape(&a.trace_id),
                escape(&a.span_id),
                a.content_hash
            ),
        };
        let sql = format!(
            "SELECT {SELECT_COLS} FROM {db}.otel_traces \
             WHERE Timestamp >= fromUnixTimestamp64Nano(toInt64({started})) \
             AND end_nanos >= {since_unix_nano}{after} \
             ORDER BY end_nanos, TraceId, SpanId, row_hash LIMIT {limit}",
            db = self.database
        );
        page_rows(&self.query_json_each_row(&sql).await?)
    }

    /// Raw spans (with events) for one thread, found as the parsers find a
    /// span's thread: its resource attributes overlaid by its span
    /// attributes, then `verdict.thread.id`, else `gen_ai.conversation.id`.
    /// An empty id names no thread. May include at-least-once duplicates;
    /// dedup is the [`crate::fact::FactStore`]'s job.
    pub async fn raw_spans_for_thread(&self, thread_id: &str) -> Result<Vec<RawSpan>, StoreError> {
        if thread_id.is_empty() {
            return Ok(Vec::new());
        }
        let esc = escape(thread_id);
        let is_thread = format!(
            "if(mapContains(mapUpdate(ResourceAttributes, SpanAttributes), '{thread}'), \
                mapUpdate(ResourceAttributes, SpanAttributes)['{thread}'], \
                mapUpdate(ResourceAttributes, SpanAttributes)['{conversation}']) = '{esc}'",
            thread = oss_verdict_schema::attrs::verdict::THREAD_ID,
            conversation = oss_verdict_schema::attrs::gen_ai::CONVERSATION_ID,
        );
        // The id is a value of the span's attributes or else of its
        // resource's. Asking for each on its own lets the exporter's bloom
        // filter indexes on those values skip the parts without it.
        let sql = format!(
            "SELECT * FROM ( \
                 SELECT {SELECT_COLS} FROM {db}.otel_traces \
                 WHERE has(mapValues(SpanAttributes), '{esc}') AND {is_thread} \
                 UNION ALL \
                 SELECT {SELECT_COLS} FROM {db}.otel_traces \
                 WHERE has(mapValues(ResourceAttributes), '{esc}') \
                   AND NOT has(mapValues(SpanAttributes), '{esc}') AND {is_thread}) \
             ORDER BY start_nanos, SpanId",
            db = self.database,
        );
        self.query_json_each_row(&sql)
            .await?
            .iter()
            .map(row_to_raw_span)
            .collect()
    }
}

#[async_trait]
impl OtelReader for ClickHouseOtelReader {
    async fn spans_for_thread(&self, thread_id: &str) -> Result<Vec<SpanRow>, StoreError> {
        Ok(self
            .raw_spans_for_thread(thread_id)
            .await?
            .into_iter()
            .map(|s| SpanRow {
                trace_id: s.trace_id,
                span_id: s.span_id,
                span_name: s.span_name,
                attributes: s.attributes,
            })
            .collect())
    }
}

/// Why [`ClickHouseOtelReader::probe`] could not read `otel_traces`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeError {
    /// The HTTP status ClickHouse (or a proxy in front of it) answered with,
    /// when it answered.
    pub status: Option<u16>,
    /// ClickHouse's exception code, when it gave one.
    pub code: Option<u32>,
    /// The connection error with its causes, or the status and the first
    /// line of the reply.
    pub message: String,
}

/// What a failed probe points to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeCause {
    /// No answer: a wrong host or port, or ClickHouse is not up yet.
    Unreachable,
    /// ClickHouse refused the user (HTTP 401 or 403): wrong credentials, or
    /// no right to read the table. Unlike the others, waiting will not fix
    /// it.
    AccessRefused,
    /// No such database (code 81).
    NoDatabase,
    /// No `otel_traces` table (code 60): the Collector creates it when it
    /// first writes.
    NoTable,
    /// `otel_traces` lacks a column the reader selects (code 47).
    ColumnsDiffer,
    /// Anything else.
    Other,
}

impl ProbeError {
    pub fn cause(&self) -> ProbeCause {
        match (self.status, self.code) {
            (None, _) => ProbeCause::Unreachable,
            (Some(401 | 403), _) => ProbeCause::AccessRefused,
            (_, Some(81)) => ProbeCause::NoDatabase,
            (_, Some(60)) => ProbeCause::NoTable,
            (_, Some(47)) => ProbeCause::ColumnsDiffer,
            _ => ProbeCause::Other,
        }
    }

    /// See [`ProbeCause::AccessRefused`].
    pub fn access_refused(&self) -> bool {
        self.cause() == ProbeCause::AccessRefused
    }
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Why a ClickHouse query failed.
#[derive(Debug)]
enum Failure {
    /// No answer: the host is unreachable, or the request timed out.
    NoAnswer(String),
    /// The reply broke off before it was complete.
    BrokenOff(String),
    /// An answer that is not a success: its status, ClickHouse's exception
    /// code when it gave one, and the first line of the reply.
    Status {
        status: u16,
        code: Option<u32>,
        reason: String,
    },
    /// A success that ClickHouse ended with an exception part way through.
    Exception { code: Option<u32>, text: String },
    /// A row that is not JSON.
    NotJson(String),
}

/// ClickHouse exception codes that a retry may get past:
/// - timeouts: TIMEOUT_EXCEEDED (159), SOCKET_TIMEOUT (209);
/// - load: TOO_MANY_SIMULTANEOUS_QUERIES (202), NO_FREE_CONNECTION (203),
///   MEMORY_LIMIT_EXCEEDED (241), CANNOT_ALLOCATE_MEMORY (173),
///   TOO_MANY_PARTS (252), CANNOT_SCHEDULE_TASK (439);
/// - the network and replicas: NETWORK_ERROR (210),
///   ALL_CONNECTION_TRIES_FAILED (279), TOO_FEW_LIVE_REPLICAS (285);
/// - Keeper: NO_ZOOKEEPER (225), KEEPER_EXCEPTION (999), and
///   TABLE_IS_READ_ONLY (242), which a replicated table is while Keeper is
///   away;
/// - QUERY_WAS_CANCELLED (394).
const PASSING_CODES: [u32; 15] = [
    159, 173, 202, 203, 209, 210, 225, 241, 242, 252, 279, 285, 394, 439, 999,
];

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAnswer(m) => write!(f, "ClickHouse did not answer: {m}"),
            Self::BrokenOff(m) => write!(f, "ClickHouse's reply broke off: {m}"),
            Self::Status { status, reason, .. } => {
                write!(f, "ClickHouse answered HTTP {status}: {reason}")
            }
            Self::Exception { text, .. } => {
                write!(f, "ClickHouse failed part way through its reply: {text}")
            }
            Self::NotJson(m) => write!(f, "ClickHouse returned a row that is not JSON: {m}"),
        }
    }
}

impl Failure {
    fn code(&self) -> Option<u32> {
        match self {
            Self::Status { code, .. } | Self::Exception { code, .. } => *code,
            _ => None,
        }
    }

    /// An outage a retry may get past is `Unavailable`: no answer; an
    /// exception whose code is one of [`PASSING_CODES`], whatever the
    /// status (ClickHouse's own code says more than the status it maps it
    /// to); or, with no code, as from a proxy, a timeout, rate limit, server
    /// error or busy answer (408, 429, 500, 502, 503, 504). Anything else,
    /// such as a missing table, a refused user or a query ClickHouse cannot
    /// run, is `Internal`: retrying will meet it again.
    fn into_store_error(self) -> StoreError {
        let outage = match (&self, self.code()) {
            (Self::NoAnswer(_) | Self::BrokenOff(_), _) => true,
            (_, Some(code)) => PASSING_CODES.contains(&code),
            (Self::Status { status, .. }, None) => {
                matches!(status, 408 | 429 | 500 | 502 | 503 | 504)
            }
            _ => false,
        };
        if outage {
            StoreError::Unavailable(self.to_string())
        } else {
            StoreError::Internal(self.to_string())
        }
    }
}

/// The code in a ClickHouse exception's text: `Code: 159. DB::Exception: ...`.
/// The code ClickHouse puts at the start of its own error text. Text that
/// only mentions "Code: " later, such as a proxy's error page, has none.
fn exception_code(text: &str) -> Option<u32> {
    let rest = text.trim_start().strip_prefix("Code: ")?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..digits].parse().ok()
}

/// An error with its causes, `error: cause: cause`, so a refused connection
/// says so rather than only that a request failed.
fn with_causes(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        let m = c.to_string();
        if !text.contains(&m) {
            text.push_str(": ");
            text.push_str(&m);
        }
        cause = c.source();
    }
    text
}

/// The first line of ClickHouse's reply, which says what failed; the rest is
/// help text. An `{"exception": ...}` line, as JSON formats wrap errors, is
/// unwrapped.
fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(an empty reply)");
    let line = exception(line).unwrap_or_else(|| line.to_owned());
    const MAX: usize = 500;
    match line.char_indices().nth(MAX) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line,
    }
}

/// The exception a line of a reply reports, if it is one:
/// `{"exception": "..."}`, as ClickHouse wraps errors in JSON formats, or
/// its plain-text form.
fn exception(line: &str) -> Option<String> {
    match serde_json::from_str::<Value>(line) {
        Ok(v) => exception_row(&v),
        // ClickHouse's own text starts with its code; a row cut off part way
        // can hold "DB::Exception" in a value, and is not one.
        Err(_) => line.starts_with("Code: ").then(|| line.to_owned()),
    }
}

fn exception_row(v: &Value) -> Option<String> {
    let o = v.as_object()?;
    match (o.len(), o.get("exception")) {
        (1, Some(Value::String(e))) => Some(e.clone()),
        _ => None,
    }
}

/// The rows of a `JSONEachRow` reply. A reply that ClickHouse had to end
/// with an exception part way through fails with that exception, rather
/// than reading it as a row.
fn json_each_row(text: &str) -> Result<Vec<Value>, Failure> {
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut rows = Vec::new();
    for line in lines() {
        let row = match serde_json::from_str::<Value>(line) {
            Ok(row) => row,
            // A reply cut short by an exception may end part way through a row.
            Err(e) => {
                return Err(lines()
                    .find_map(exception)
                    .map_or_else(|| Failure::NotJson(e.to_string()), cut_short))
            }
        };
        if let Some(e) = exception_row(&row) {
            return Err(cut_short(e));
        }
        rows.push(row);
    }
    Ok(rows)
}

fn cut_short(text: String) -> Failure {
    Failure::Exception {
        code: exception_code(&text),
        text,
    }
}

/// A page of rows as ClickHouse returns them (`JSONEachRow`, with the
/// columns the reader selects) as [`PageRow`]s. A row that is not a span is
/// passed with its reason; a row whose position cannot be read fails the
/// page, since paging on from a guessed position would read from the wrong
/// place.
pub fn page_rows(rows: &[Value]) -> Result<Vec<PageRow>, StoreError> {
    rows.iter()
        .map(|row| {
            let id = |k: &str| match row.get(k) {
                Some(Value::String(s)) => Ok(s.clone()),
                other => Err(bad(format_args!("{k} is not a string: {other:?}"))),
            };
            let position = SpanPosition {
                end_unix_nano: as_i64(&row["end_nanos"], "end_nanos")?,
                trace_id: id("TraceId")?,
                span_id: id("SpanId")?,
                content_hash: as_u64(&row["row_hash"], "row_hash")?,
            };
            let span = row_to_raw_span(row).map_err(|e| e.to_string());
            Ok(PageRow { position, span })
        })
        .collect()
}

/// Split `scheme://user:pass@host...` into (base-without-userinfo, user, pass).
fn split_userinfo(url: &str) -> (String, Option<String>, Option<String>) {
    let Some((scheme, rest)) = url.split_once("://") else {
        return (url.to_owned(), None, None);
    };
    let Some((creds, host)) = rest.split_once('@') else {
        return (url.to_owned(), None, None);
    };
    let (user, pass) = match creds.split_once(':') {
        Some((u, p)) => (u.to_owned(), Some(p.to_owned())),
        None => (creds.to_owned(), None),
    };
    (format!("{scheme}://{host}"), Some(user), pass)
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn bad(what: impl std::fmt::Display) -> StoreError {
    StoreError::Internal(format!("clickhouse row: {what}"))
}

fn str_map(v: &Value) -> Result<BTreeMap<String, String>, StoreError> {
    let Some(obj) = v.as_object() else {
        return Ok(BTreeMap::new());
    };
    obj.iter()
        .map(|(k, val)| match val.as_str() {
            Some(s) => Ok((k.clone(), s.to_owned())),
            None => Err(bad(format_args!("attribute {k} is not a string"))),
        })
        .collect()
}

/// ClickHouse JSON output may quote 64-bit integers; accept either form.
fn as_i64(v: &Value, what: &str) -> Result<i64, StoreError> {
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
    .ok_or_else(|| bad(format_args!("{what} is not an integer: {v}")))
}

fn as_u64(v: &Value, what: &str) -> Result<u64, StoreError> {
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
    .ok_or_else(|| bad(format_args!("{what} is not an unsigned integer: {v}")))
}

fn row_to_raw_span(row: &Value) -> Result<RawSpan, StoreError> {
    let s = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let trace_id = s("TraceId");
    let span_id = s("SpanId");
    if trace_id.is_empty() || span_id.is_empty() {
        return Err(bad("span without TraceId or SpanId"));
    }
    let mut attributes = str_map(&row["ResourceAttributes"])?;
    attributes.remove("service.name");
    attributes.extend(str_map(&row["SpanAttributes"])?);

    // Parallel event arrays: ev_ts[i], ev_name[i], ev_attrs[i].
    let list = |k: &str| row[k].as_array().cloned().unwrap_or_default();
    let (names, times, eattrs) = (list("ev_name"), list("ev_ts"), list("ev_attrs"));
    if times.len() != names.len() || eattrs.len() != names.len() {
        return Err(bad("event arrays differ in length"));
    }
    let events = names
        .iter()
        .zip(&times)
        .zip(&eattrs)
        .map(|((name, time), attrs)| {
            Ok(RawEvent {
                trace_id: trace_id.clone(),
                span_id: span_id.clone(),
                event_name: name.as_str().unwrap_or("").to_owned(),
                time_unix_nano: as_i64(time, "event time")?,
                attributes: str_map(attrs)?,
            })
        })
        .collect::<Result<_, StoreError>>()?;

    Ok(RawSpan {
        parent_span_id: s("ParentSpanId"),
        span_name: s("SpanName"),
        service_name: s("ServiceName"),
        start_unix_nano: as_i64(&row["start_nanos"], "start_nanos")?,
        end_unix_nano: as_i64(&row["end_nanos"], "end_nanos")?,
        trace_id,
        span_id,
        attributes,
        events,
    }
    .without_nul())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row as ClickHouse's JSONEachRow prints it: quoted 64-bit integers and
    /// a separate resource-attribute map. It must flatten to exactly what the
    /// OTLP parser yields for the same span, or the two paths hash differently.
    #[test]
    fn a_clickhouse_row_matches_the_otlp_parse_of_the_same_span() {
        let row = serde_json::json!({
            "TraceId": "t", "SpanId": "s", "ParentSpanId": "", "SpanName": "chat m",
            "ServiceName": "adam", "start_nanos": "1793300000000000001",
            "end_nanos": "1793300000000000002",
            "ResourceAttributes": {"service.name": "adam", "team.id": "org_1"},
            "SpanAttributes": {"verdict.cost.usd": "1"},
            "ev_ts": ["1793300000000000003"], "ev_name": ["verdict.acceptance"],
            "ev_attrs": [{"verdict.idempotency_key": "k"}]
        });
        let otlp = serde_json::json!({ "resourceSpans": [{
            "resource": { "attributes": [
                {"key": "service.name", "value": {"stringValue": "adam"}},
                {"key": "team.id", "value": {"stringValue": "org_1"}}]},
            "scopeSpans": [{ "spans": [{
                "traceId": "t", "spanId": "s", "name": "chat m",
                "startTimeUnixNano": "1793300000000000001", "endTimeUnixNano": "1793300000000000002",
                "attributes": [{"key": "verdict.cost.usd", "value": {"doubleValue": 1.0}}],
                "events": [{ "name": "verdict.acceptance", "timeUnixNano": "1793300000000000003",
                    "attributes": [{"key": "verdict.idempotency_key", "value": {"stringValue": "k"}}]}]
            }]}]
        }]});
        let from_ch = row_to_raw_span(&row).unwrap();
        let from_otlp = crate::otlp::parse_traces(&otlp).unwrap().remove(0);
        assert_eq!(from_ch, from_otlp);
        assert_eq!(from_ch.events[0].time_unix_nano, 1_793_300_000_000_000_003);
    }

    #[test]
    fn a_spans_own_value_wins_over_its_resource() {
        let row = serde_json::json!({
            "TraceId": "t", "SpanId": "s", "SpanName": "agent.turn", "ServiceName": "a",
            "start_nanos": "1", "end_nanos": "2",
            "ResourceAttributes": {"service.name": "a", "verdict.thread.id": "launcher"},
            "SpanAttributes": {"verdict.thread.id": "span"},
            "ev_ts": [], "ev_name": [], "ev_attrs": []
        });
        let otlp = serde_json::json!({ "resourceSpans": [{
            "resource": { "attributes": [
                {"key": "service.name", "value": {"stringValue": "a"}},
                {"key": "verdict.thread.id", "value": {"stringValue": "launcher"}}]},
            "scopeSpans": [{ "spans": [{
                "traceId": "t", "spanId": "s", "name": "agent.turn",
                "startTimeUnixNano": "1", "endTimeUnixNano": "2",
                "attributes": [{"key": "verdict.thread.id", "value": {"stringValue": "span"}}]
            }]}]
        }]});
        let from_ch = row_to_raw_span(&row).unwrap();
        let from_otlp = crate::otlp::parse_traces(&otlp).unwrap().remove(0);
        for s in [&from_ch, &from_otlp] {
            let fact = crate::canon::SpanFact::from_raw(s);
            assert_eq!(fact.thread_id.as_deref(), Some("span"));
        }
        assert_eq!(from_ch, from_otlp);
    }

    #[test]
    fn unreadable_rows_are_errors_not_zeros() {
        let mut row = serde_json::json!({
            "TraceId": "t", "SpanId": "s", "start_nanos": "1", "end_nanos": "2",
            "ev_ts": ["2026-10-30 12:00:00.123456789"], "ev_name": ["e"], "ev_attrs": [{}]
        });
        assert!(row_to_raw_span(&row).is_err(), "date-string event time");
        row["ev_ts"] = serde_json::json!(["3"]);
        assert!(row_to_raw_span(&row).is_ok());
        row["SpanId"] = "".into();
        assert!(row_to_raw_span(&row).is_err(), "empty span id");
    }

    #[test]
    fn nul_characters_become_replacement_characters() {
        let row = serde_json::json!({
            "TraceId": "t", "SpanId": "s", "SpanName": "chat\u{0}m",
            "start_nanos": "1", "end_nanos": "2",
            "SpanAttributes": {"check.id": "bad\u{0}check"},
            "ev_ts": ["2"], "ev_name": ["e"], "ev_attrs": [{"k\u{0}": "v"}]
        });
        let span = row_to_raw_span(&row).unwrap();
        assert_eq!(span.span_name, "chat\u{FFFD}m");
        assert_eq!(span.attributes["check.id"], "bad\u{FFFD}check");
        assert!(span.events[0].attributes.contains_key("k\u{FFFD}"));
    }

    #[test]
    fn a_reply_that_ends_in_an_exception_fails_with_it() {
        let row = r#"{"TraceId":"t","SpanId":"s"}"#;
        let ended = format!(
            "{row}\n{{\"exception\": \"Code: 159. DB::Exception: Timeout exceeded. (TIMEOUT_EXCEEDED)\"}}\n"
        );
        match json_each_row(&ended) {
            Err(Failure::Exception { code, text }) => {
                assert_eq!(code, Some(159));
                assert!(text.starts_with("Code: 159."), "{text}");
            }
            other => panic!("{other:?}"),
        }
        // Cut off part way through a row, with the exception in plain text.
        let cut = format!("{row}\n{{\"TraceId\":\"t2\nCode: 241. DB::Exception: Memory limit\n");
        assert!(matches!(
            json_each_row(&cut),
            Err(Failure::Exception {
                code: Some(241),
                ..
            })
        ));
        assert_eq!(json_each_row(&format!("{row}\n{row}\n")).unwrap().len(), 2);
    }

    #[test]
    fn only_failures_a_retry_may_get_past_are_outages() {
        let outage = |f: Failure| matches!(f.into_store_error(), StoreError::Unavailable(_));
        let status = |status, code| Failure::Status {
            status,
            code,
            reason: String::new(),
        };
        let exception = |text: &str| cut_short(text.into());
        // By ClickHouse's exception code: timeouts, load, the network,
        // replicas, Keeper and a cancelled query.
        for code in [
            159, 173, 202, 203, 209, 210, 225, 241, 242, 252, 279, 285, 394, 439, 999,
        ] {
            assert!(outage(status(500, Some(code))), "{code}");
            assert!(outage(status(404, Some(code))), "{code}");
        }
        for code in [47, 60, 62, 81, 192, 497, 516] {
            assert!(!outage(status(500, Some(code))), "{code}");
            assert!(!outage(status(404, Some(code))), "{code}");
        }
        assert!(outage(exception(
            "Code: 159. DB::Exception: Timeout exceeded"
        )));
        assert!(!outage(exception("Code: 395. DB::Exception: throwIf")));
        assert!(!outage(exception("DB::Exception without a code")));
        // ClickHouse's own code decides, whatever the status it maps it to:
        // a file it cannot open is no outage, even as a 503.
        for s in [408, 429, 500, 502, 503, 504] {
            assert!(!outage(status(s, Some(76))), "{s} with code 76");
            assert!(outage(status(s, Some(159))), "{s} with code 159");
        }
        // Without a code, as from a proxy: a timeout, rate limit, server
        // error or busy answer is an outage.
        for s in [408, 429, 500, 502, 503, 504] {
            assert!(outage(status(s, None)), "{s}");
        }
        for s in [300, 400, 401, 403, 404, 413, 501] {
            assert!(!outage(status(s, None)), "{s}");
        }
        assert!(outage(Failure::NoAnswer("connection refused".into())));
        assert!(outage(Failure::BrokenOff("connection reset".into())));
        assert!(!outage(Failure::NotJson("expected value".into())));
    }

    #[test]
    fn a_probe_names_what_it_points_to() {
        let cause = |status, code| {
            ProbeError {
                status,
                code,
                message: String::new(),
            }
            .cause()
        };
        assert_eq!(cause(None, None), ProbeCause::Unreachable);
        assert_eq!(cause(Some(401), None), ProbeCause::AccessRefused);
        assert_eq!(cause(Some(403), Some(516)), ProbeCause::AccessRefused);
        assert_eq!(cause(Some(404), Some(81)), ProbeCause::NoDatabase);
        assert_eq!(cause(Some(404), Some(60)), ProbeCause::NoTable);
        assert_eq!(cause(Some(404), Some(47)), ProbeCause::ColumnsDiffer);
        assert_eq!(cause(Some(404), None), ProbeCause::Other);
        assert_eq!(cause(Some(500), Some(241)), ProbeCause::Other);
    }

    /// A server on a free port that answers every request with `reply`.
    fn answering(reply: &'static str) -> String {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let _ = s.read(&mut [0u8; 65536]);
                let _ = s.write_all(reply.as_bytes());
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    #[tokio::test]
    async fn the_exception_code_header_decides_an_outage() {
        let read = |status: &str, header: Option<u32>, body: &str| {
            let header = header
                .map(|c| format!("X-ClickHouse-Exception-Code: {c}\r\n"))
                .unwrap_or_default();
            let reply = format!(
                "HTTP/1.1 {status}\r\n{header}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let url = answering(Box::leak(reply.into_boxed_str()));
            async move {
                ClickHouseOtelReader::from_url(&url, "otel")
                    .unwrap()
                    .raw_spans_page(0, None, 10)
                    .await
            }
        };
        let outage = |r: Result<Vec<PageRow>, StoreError>| match r {
            Err(StoreError::Unavailable(_)) => true,
            Err(StoreError::Internal(_)) => false,
            other => panic!("{other:?}"),
        };
        // The header and the body disagree: the header wins.
        let permanent = read(
            "500 Internal Server Error",
            Some(60),
            "Code: 241. DB::Exception",
        );
        assert!(!outage(permanent.await));
        let passing = read("404 Not Found", Some(241), "Code: 60. DB::Exception");
        assert!(outage(passing.await));
        // No header: the code in the body decides.
        let body_passing = read("404 Not Found", None, "Code: 241. DB::Exception");
        assert!(outage(body_passing.await));
        let body_permanent = read("500 Internal Server Error", None, "Code: 60. DB::Exception");
        assert!(!outage(body_permanent.await));
        // ClickHouse's code beats the status it maps it to; a proxy's busy
        // answer, with no code, is an outage.
        let cannot_open = read(
            "503 Service Unavailable",
            Some(76),
            "Code: 76. DB::Exception",
        );
        assert!(!outage(cannot_open.await));
        assert!(outage(read("503 Service Unavailable", None, "busy").await));
        // A proxy's page that mentions a code is not ClickHouse's code.
        let proxy = read(
            "503 Service Unavailable",
            None,
            "Error Code: 76 from the proxy",
        );
        assert!(outage(proxy.await));
    }

    #[test]
    fn a_row_cut_off_part_way_is_not_taken_for_an_exception() {
        let row = r#"{"TraceId":"t","SpanId":"s"}"#;
        let cut =
            format!("{row}\n{{\"TraceId\":\"t2\",\"SpanAttributes\":{{\"m\":\"DB::Exception\n");
        assert!(matches!(json_each_row(&cut), Err(Failure::NotJson(_))));
    }

    #[test]
    fn a_page_fails_on_a_row_whose_position_cannot_be_read() {
        let row = serde_json::json!({
            "TraceId": "t", "SpanId": "s", "start_nanos": "1", "end_nanos": "2", "row_hash": "7"
        });
        assert_eq!(
            page_rows(std::slice::from_ref(&row)).unwrap()[0]
                .position
                .end_unix_nano,
            2
        );
        let mut bad = row.clone();
        bad["end_nanos"] = "2026-11-05 12:00:00.000000000".into();
        assert!(page_rows(&[bad]).is_err());
        for id in ["TraceId", "SpanId"] {
            let mut bad = row.clone();
            bad[id] = serde_json::json!(7);
            assert!(page_rows(&[bad.clone()]).is_err(), "{id} not a string");
            bad.as_object_mut().unwrap().remove(id);
            assert!(page_rows(&[bad]).is_err(), "{id} missing");
        }
    }

    #[test]
    fn userinfo_is_split_out() {
        let (base, u, p) = split_userinfo("http://otel:otel@localhost:8123");
        assert_eq!(base, "http://localhost:8123");
        assert_eq!(u.as_deref(), Some("otel"));
        assert_eq!(p.as_deref(), Some("otel"));
        let (base, u, p) = split_userinfo("http://localhost:8123");
        assert_eq!(base, "http://localhost:8123");
        assert!(u.is_none() && p.is_none());
    }
}
