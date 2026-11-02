//! Read-only seam over raw OTel tables in ClickHouse (`otel_traces`,
//! `otel_logs`, written by the OTel Collector clickhouse exporter). The service
//! only reads ClickHouse; it never writes there. Dedup happens downstream in
//! the Postgres [`crate::fact::FactStore`], not with read-side `argMax`.

use crate::otlp::{RawEvent, RawSpan};
use crate::StoreError;
use async_trait::async_trait;
use serde_json::Value;
use std::collections::BTreeMap;

/// One span row with its attributes flattened. Kept for the M1 trait surface.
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
}

const SELECT_COLS: &str = "TraceId, SpanId, ParentSpanId, SpanName, ServiceName, \
     toInt64(toUnixTimestamp64Nano(Timestamp)) AS start_nanos, \
     toInt64(toUnixTimestamp64Nano(Timestamp)) + toInt64(Duration) AS end_nanos, \
     SpanAttributes, Events.Timestamp AS ev_ts, Events.Name AS ev_name, \
     Events.Attributes AS ev_attrs";

impl ClickHouseOtelReader {
    /// Build a reader from a `CLICKHOUSE_URL`-style string.
    pub fn from_url(url: &str, database: &str) -> Result<Self, StoreError> {
        let (base, user, pass) = split_userinfo(url);
        Ok(Self {
            client: reqwest::Client::new(),
            base,
            user,
            pass,
            database: database.to_owned(),
        })
    }

    async fn query_json_each_row(&self, sql: &str) -> Result<Vec<Value>, StoreError> {
        let full = format!("{sql} FORMAT JSONEachRow");
        let mut req = self.client.post(&self.base).body(full);
        if let Some(u) = &self.user {
            req = req.basic_auth(u, self.pass.clone());
        }
        let resp = req
            .send()
            .await
            .map_err(|e| StoreError::Unavailable(e.to_string()))?;
        if !resp.status().is_success() {
            let code = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(StoreError::Unavailable(format!(
                "clickhouse {code}: {body}"
            )));
        }
        let text = resp
            .text()
            .await
            .map_err(|e| StoreError::Unavailable(e.to_string()))?;
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).map_err(|e| StoreError::Unavailable(e.to_string())))
            .collect()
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

    /// Raw spans whose timestamp is at or after `since_unix_nano`. Callers pass
    /// `watermark - overlap` so a rescan covers late/out-of-order spans; the
    /// insert-only fact store makes the overlap idempotent.
    pub async fn raw_spans_since(&self, since_unix_nano: i64) -> Result<Vec<RawSpan>, StoreError> {
        let sql = format!(
            "SELECT {SELECT_COLS} FROM {db}.otel_traces \
             WHERE toInt64(toUnixTimestamp64Nano(Timestamp)) >= {since_unix_nano} \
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

fn str_map(v: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            out.insert(k.clone(), val.as_str().unwrap_or("").to_owned());
        }
    }
    out
}

fn as_i64(v: &Value) -> i64 {
    match v {
        Value::String(s) => s.parse().unwrap_or(0),
        Value::Number(n) => n.as_i64().unwrap_or(0),
        _ => 0,
    }
}

fn row_to_raw_span(row: &Value) -> Result<RawSpan, StoreError> {
    let s = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let trace_id = s("TraceId");
    let span_id = s("SpanId");
    let attributes = str_map(&row["SpanAttributes"]);

    // Parallel event arrays: ev_ts[i], ev_name[i], ev_attrs[i].
    let names = row["ev_name"].as_array().cloned().unwrap_or_default();
    let times = row["ev_ts"].as_array().cloned().unwrap_or_default();
    let eattrs = row["ev_attrs"].as_array().cloned().unwrap_or_default();
    let mut events = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        events.push(RawEvent {
            trace_id: trace_id.clone(),
            span_id: span_id.clone(),
            event_name: name.as_str().unwrap_or("").to_owned(),
            time_unix_nano: times.get(i).map(as_i64).unwrap_or(0),
            attributes: eattrs.get(i).map(str_map).unwrap_or_default(),
        });
    }

    Ok(RawSpan {
        trace_id,
        span_id,
        parent_span_id: s("ParentSpanId"),
        span_name: s("SpanName"),
        service_name: s("ServiceName"),
        start_unix_nano: as_i64(&row["start_nanos"]),
        end_unix_nano: as_i64(&row["end_nanos"]),
        attributes,
        events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
