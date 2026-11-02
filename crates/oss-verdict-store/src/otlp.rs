//! Parse OTLP/JSON `ExportTraceServiceRequest` into flat span and event
//! records. Attribute values are rendered to strings the same way the
//! ClickHouse exporter renders them into `Map(String, String)` columns, so a
//! fixture parsed here and the same fixture read back from `otel_traces` yield
//! the same attribute strings (and therefore the same canonical payload hash).

use serde_json::Value;
use std::collections::BTreeMap;

/// A span flattened out of OTLP, independent of transport (OTLP JSON or a
/// ClickHouse `otel_traces` row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSpan {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: String,
    pub span_name: String,
    pub service_name: String,
    pub start_unix_nano: i64,
    pub end_unix_nano: i64,
    /// Span attributes merged with the resource attributes the exporter folds
    /// in (`service.name` stays separate in its own column).
    pub attributes: BTreeMap<String, String>,
    pub events: Vec<RawEvent>,
}

/// A span event (or OTLP log record) flattened out of OTLP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEvent {
    pub trace_id: String,
    pub span_id: String,
    pub event_name: String,
    pub time_unix_nano: i64,
    pub attributes: BTreeMap<String, String>,
}

/// Render one OTLP `anyValue` to the string the ClickHouse exporter would
/// store. Arrays and kvlists become compact JSON (matching the exporter's
/// `["shim_a","shim_b"]`); scalars become their plain string form.
pub fn any_value_to_string(v: &Value) -> String {
    if let Some(s) = v.get("stringValue").and_then(Value::as_str) {
        return s.to_owned();
    }
    if let Some(s) = v.get("intValue") {
        // OTLP encodes int64 as a JSON string, but tolerate a JSON number too.
        return match s {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
    }
    if let Some(d) = v.get("doubleValue") {
        return d.to_string();
    }
    if let Some(b) = v.get("boolValue").and_then(Value::as_bool) {
        return b.to_string();
    }
    if let Some(arr) = v.get("arrayValue").and_then(|a| a.get("values")) {
        let items: Vec<Value> = arr
            .as_array()
            .map(|xs| xs.iter().map(any_value_to_json).collect())
            .unwrap_or_default();
        return Value::Array(items).to_string();
    }
    if let Some(kvs) = v.get("kvlistValue").and_then(|k| k.get("values")) {
        return kvs.to_string();
    }
    if let Some(b) = v.get("bytesValue").and_then(Value::as_str) {
        return b.to_owned();
    }
    String::new()
}

/// Like [`any_value_to_string`] but keeps JSON scalars typed (for array/kvlist
/// element rendering).
fn any_value_to_json(v: &Value) -> Value {
    if let Some(s) = v.get("stringValue") {
        return s.clone();
    }
    if let Some(s) = v.get("intValue").and_then(Value::as_str) {
        return Value::String(s.to_owned());
    }
    if let Some(d) = v.get("doubleValue") {
        return d.clone();
    }
    if let Some(b) = v.get("boolValue") {
        return b.clone();
    }
    Value::String(any_value_to_string(v))
}

fn attributes(list: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(arr) = list.and_then(Value::as_array) {
        for kv in arr {
            if let Some(k) = kv.get("key").and_then(Value::as_str) {
                out.insert(k.to_owned(), any_value_to_string(&kv["value"]));
            }
        }
    }
    out
}

fn nano(v: &Value, key: &str) -> i64 {
    match &v[key] {
        Value::String(s) => s.parse().unwrap_or(0),
        Value::Number(n) => n.as_i64().unwrap_or(0),
        _ => 0,
    }
}

/// Parse an OTLP/JSON `ExportTraceServiceRequest` into flat spans (each
/// carrying its events). Resource attributes are folded into every span's map
/// (except `service.name`, which the exporter keeps in its own column).
pub fn parse_traces(req: &Value) -> Vec<RawSpan> {
    let mut spans = Vec::new();
    let Some(rspans) = req.get("resourceSpans").and_then(Value::as_array) else {
        return spans;
    };
    for rs in rspans {
        let res_attrs = attributes(rs.get("resource").and_then(|r| r.get("attributes")));
        let service_name = res_attrs.get("service.name").cloned().unwrap_or_default();
        for ss in rs
            .get("scopeSpans")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            for sp in ss
                .get("spans")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let trace_id = sp["traceId"].as_str().unwrap_or_default().to_owned();
                let span_id = sp["spanId"].as_str().unwrap_or_default().to_owned();
                let mut attrs = res_attrs.clone();
                attrs.remove("service.name");
                attrs.extend(attributes(sp.get("attributes")));
                let events = sp
                    .get("events")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|e| RawEvent {
                        trace_id: trace_id.clone(),
                        span_id: span_id.clone(),
                        event_name: e["name"].as_str().unwrap_or_default().to_owned(),
                        time_unix_nano: nano(e, "timeUnixNano"),
                        attributes: attributes(e.get("attributes")),
                    })
                    .collect();
                spans.push(RawSpan {
                    trace_id,
                    span_id,
                    parent_span_id: sp["parentSpanId"].as_str().unwrap_or_default().to_owned(),
                    span_name: sp["name"].as_str().unwrap_or_default().to_owned(),
                    service_name: service_name.clone(),
                    start_unix_nano: nano(sp, "startTimeUnixNano"),
                    end_unix_nano: nano(sp, "endTimeUnixNano"),
                    attributes: attrs,
                    events,
                });
            }
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_attribute_renders_like_the_exporter() {
        let v = serde_json::json!({
            "arrayValue": { "values": [{"stringValue":"shim_a"},{"stringValue":"shim_b"}] }
        });
        assert_eq!(any_value_to_string(&v), r#"["shim_a","shim_b"]"#);
    }

    #[test]
    fn int_attribute_is_the_bare_digits() {
        assert_eq!(
            any_value_to_string(&serde_json::json!({ "intValue": "12000" })),
            "12000"
        );
    }
}
