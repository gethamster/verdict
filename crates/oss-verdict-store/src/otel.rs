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
/// same way the OTLP parser folds them.
const SELECT_COLS: &str = "TraceId, SpanId, ParentSpanId, SpanName, ServiceName, \
     toInt64(toUnixTimestamp64Nano(Timestamp)) AS start_nanos, \
     toInt64(toUnixTimestamp64Nano(Timestamp)) + toInt64(Duration) AS end_nanos, \
     ResourceAttributes, SpanAttributes, \
     arrayMap(t -> toInt64(toUnixTimestamp64Nano(t)), Events.Timestamp) AS ev_ts, \
     Events.Name AS ev_name, Events.Attributes AS ev_attrs";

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

    /// Read spans that lasted up to `nanos` (default a day). Longer spans are
    /// not read: each page looks back this far from its start bound.
    pub fn with_max_span(mut self, nanos: i64) -> Self {
        self.max_span_nanos = nanos.max(0);
        self
    }

    /// Check that `otel_traces` can be read: a 4xx (bad credentials, unknown
    /// database or table) is `Internal`, an outage `Unavailable`.
    pub async fn probe(&self) -> Result<(), StoreError> {
        self.query_json_each_row(&format!(
            "SELECT 1 FROM {}.otel_traces LIMIT 0",
            self.database
        ))
        .await
        .map(|_| ())
    }

    async fn query_json_each_row(&self, sql: &str) -> Result<Vec<Value>, StoreError> {
        let full = format!("{sql} FORMAT JSONEachRow");
        let mut req = self.client.post(&self.base).body(full);
        if let Some(u) = &self.user {
            req = req.basic_auth(u, self.pass.clone());
        }
        // Transport failures and 5xx are outages worth retrying; a 4xx (bad SQL,
        // auth) or an unreadable row is a fault that a retry will not fix.
        let resp = req
            .send()
            .await
            .map_err(|e| StoreError::Unavailable(e.to_string()))?;
        let code = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| StoreError::Unavailable(format!("clickhouse {code}: {e}")))?;
        if code.is_server_error() {
            return Err(StoreError::Unavailable(format!(
                "clickhouse {code}: {text}"
            )));
        }
        if !code.is_success() {
            return Err(StoreError::Internal(format!("clickhouse {code}: {text}")));
        }
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                serde_json::from_str(l).map_err(|e| {
                    StoreError::Internal(format!("clickhouse returned a row that is not JSON: {e}"))
                })
            })
            .collect()
    }

    /// One page of span rows that ended at or after `since_unix_nano`, in
    /// `(end, trace id, span id)` order, after the position `after` when
    /// given. Each row is a span, or why it could not be read, with its
    /// position either way, so a bad row is reported and passed rather than
    /// read again forever. May include at-least-once duplicates; dedup is the
    /// [`crate::fact::FactStore`]'s job.
    pub async fn raw_spans_page(
        &self,
        since_unix_nano: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<PageRow>, StoreError> {
        let after = match after {
            None => String::new(),
            Some(a) => format!(
                " AND (end_nanos, TraceId, SpanId) > ({}, '{}', '{}')",
                a.end_unix_nano,
                escape(&a.trace_id),
                escape(&a.span_id)
            ),
        };
        // The start bound lets ClickHouse skip old parts; a span counts by
        // when it ended, so one that ran long is still read.
        let started = since_unix_nano.saturating_sub(self.max_span_nanos).max(0);
        let sql = format!(
            "SELECT {SELECT_COLS} FROM {db}.otel_traces \
             WHERE Timestamp >= fromUnixTimestamp64Nano(toInt64({started})) \
             AND end_nanos >= {since_unix_nano}{after} \
             ORDER BY end_nanos, TraceId, SpanId LIMIT {limit}",
            db = self.database
        );
        Ok(self
            .query_json_each_row(&sql)
            .await?
            .iter()
            .map(|row| {
                let id = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                let position = SpanPosition {
                    end_unix_nano: as_i64(&row["end_nanos"], "end_nanos").unwrap_or(0),
                    trace_id: id("TraceId"),
                    span_id: id("SpanId"),
                };
                let span = row_to_raw_span(row).map_err(|e| e.to_string());
                PageRow { position, span }
            })
            .collect())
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

/// ClickHouse JSON output quotes 64-bit integers; accept either form.
fn as_i64(v: &Value, what: &str) -> Result<i64, StoreError> {
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
    .ok_or_else(|| bad(format_args!("{what} is not an integer: {v}")))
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
