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
            status: match f {
                Failure::Status(status, _) => Some(status),
                _ => None,
            },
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
        let text = resp
            .text()
            .await
            .map_err(|e| Failure::BrokenOff(with_causes(&e)))?;
        if !(200..300).contains(&status) {
            return Err(Failure::Status(status, first_line(&text)));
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

    /// Raw spans (with events) for one `supabuild.thread.id`. May include
    /// at-least-once duplicates; dedup is the [`crate::fact::FactStore`]'s job.
    pub async fn raw_spans_for_thread(&self, thread_id: &str) -> Result<Vec<RawSpan>, StoreError> {
        let esc = escape(thread_id);
        let sql = format!(
            "SELECT {SELECT_COLS} FROM {db}.otel_traces \
             WHERE SpanAttributes['supabuild.thread.id'] = '{esc}' \
             ORDER BY start_nanos, SpanId",
            db = self.database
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
    /// The connection error with its causes, or the status and the first
    /// line of the reply.
    pub message: String,
}

impl ProbeError {
    /// ClickHouse refused the user (HTTP 401 or 403): wrong credentials, or
    /// no right to read the table. Unlike a missing table or an unreachable
    /// host, waiting will not fix it.
    pub fn access_refused(&self) -> bool {
        matches!(self.status, Some(401 | 403))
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
    /// An answer that is not a success: the status, and the first line.
    Status(u16, String),
    /// A success that ClickHouse ended with an exception part way through.
    Exception(String),
    /// A row that is not JSON.
    NotJson(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAnswer(m) => write!(f, "ClickHouse did not answer: {m}"),
            Self::BrokenOff(m) => write!(f, "ClickHouse's reply broke off: {m}"),
            Self::Status(status, m) => write!(f, "ClickHouse answered HTTP {status}: {m}"),
            Self::Exception(m) => write!(f, "ClickHouse failed part way through its reply: {m}"),
            Self::NotJson(m) => write!(f, "ClickHouse returned a row that is not JSON: {m}"),
        }
    }
}

impl Failure {
    /// An outage worth retrying is `Unavailable`: no answer, a timeout
    /// (408), a rate limit (429), a server or proxy error (5xx), or a query
    /// that failed after it started. Anything else is `Internal`.
    fn into_store_error(self) -> StoreError {
        let outage = match &self {
            Self::NoAnswer(_) | Self::BrokenOff(_) | Self::Exception(_) => true,
            Self::Status(status, _) => matches!(status, 408 | 429 | 500..=599),
            Self::NotJson(_) => false,
        };
        if outage {
            StoreError::Unavailable(self.to_string())
        } else {
            StoreError::Internal(self.to_string())
        }
    }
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
        Err(_) => {
            (line.starts_with("Code: ") || line.contains("DB::Exception")).then(|| line.to_owned())
        }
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
                    .map_or_else(|| Failure::NotJson(e.to_string()), Failure::Exception))
            }
        };
        if let Some(e) = exception_row(&row) {
            return Err(Failure::Exception(e));
        }
        rows.push(row);
    }
    Ok(rows)
}

/// A page of rows as ClickHouse returns them (`JSONEachRow`, with the
/// columns the reader selects) as [`PageRow`]s. A row that is not a span is
/// passed with its reason; a row whose position cannot be read fails the
/// page, since paging on from a guessed position would read from the wrong
/// place.
pub fn page_rows(rows: &[Value]) -> Result<Vec<PageRow>, StoreError> {
    rows.iter()
        .map(|row| {
            let id = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
            let position = SpanPosition {
                end_unix_nano: as_i64(&row["end_nanos"], "end_nanos")?,
                trace_id: id("TraceId"),
                span_id: id("SpanId"),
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
            "SpanAttributes": {"supabuild.cost.usd": "1"},
            "ev_ts": ["1793300000000000003"], "ev_name": ["supabuild.acceptance"],
            "ev_attrs": [{"supabuild.idempotency_key": "k"}]
        });
        let otlp = serde_json::json!({ "resourceSpans": [{
            "resource": { "attributes": [
                {"key": "service.name", "value": {"stringValue": "adam"}},
                {"key": "team.id", "value": {"stringValue": "org_1"}}]},
            "scopeSpans": [{ "spans": [{
                "traceId": "t", "spanId": "s", "name": "chat m",
                "startTimeUnixNano": "1793300000000000001", "endTimeUnixNano": "1793300000000000002",
                "attributes": [{"key": "supabuild.cost.usd", "value": {"doubleValue": 1.0}}],
                "events": [{ "name": "supabuild.acceptance", "timeUnixNano": "1793300000000000003",
                    "attributes": [{"key": "supabuild.idempotency_key", "value": {"stringValue": "k"}}]}]
            }]}]
        }]});
        let from_ch = row_to_raw_span(&row).unwrap();
        let from_otlp = crate::otlp::parse_traces(&otlp).unwrap().remove(0);
        assert_eq!(from_ch, from_otlp);
        assert_eq!(from_ch.events[0].time_unix_nano, 1_793_300_000_000_000_003);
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
            Err(Failure::Exception(e)) => assert!(e.starts_with("Code: 159."), "{e}"),
            other => panic!("{other:?}"),
        }
        // Cut off part way through a row, with the exception in plain text.
        let cut = format!("{row}\n{{\"TraceId\":\"t2\nCode: 241. DB::Exception: Memory limit\n");
        assert!(matches!(json_each_row(&cut), Err(Failure::Exception(_))));
        assert_eq!(json_each_row(&format!("{row}\n{row}\n")).unwrap().len(), 2);
        // A failure is an outage only when retrying may get past it.
        assert!(matches!(
            Failure::Status(408, String::new()).into_store_error(),
            StoreError::Unavailable(_)
        ));
        assert!(matches!(
            Failure::Status(404, String::new()).into_store_error(),
            StoreError::Internal(_)
        ));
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
        let mut bad = row;
        bad["end_nanos"] = "2026-11-05 12:00:00.000000000".into();
        assert!(page_rows(&[bad]).is_err());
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
