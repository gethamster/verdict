//! Parse OTLP/JSON `ExportTraceServiceRequest` into flat span and event
//! records. Attribute values are rendered to strings the same way the
//! ClickHouse exporter renders them into `Map(String, String)` columns, so a
//! fixture parsed here and the same fixture read back from `otel_traces` yield
//! the same attribute strings (and therefore the same canonical payload hash).

use serde_json::Value;
use std::collections::BTreeMap;

/// An OTLP payload that cannot be turned into spans without guessing.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid OTLP: {0}")]
pub struct ParseError(pub String);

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
    /// Resource attributes overlaid by span attributes. `service.name` is not
    /// included; it is `service_name`.
    pub attributes: BTreeMap<String, String>,
    pub events: Vec<RawEvent>,
}

impl RawSpan {
    /// The span with every NUL character replaced by U+FFFD. Postgres cannot
    /// store NUL in text, and OTLP lets it through, so both readers apply
    /// this and their payload hashes still agree.
    pub fn without_nul(mut self) -> Self {
        fn clean(s: &mut String) {
            if s.contains('\0') {
                *s = s.replace('\0', "\u{FFFD}");
            }
        }
        fn clean_map(m: &mut BTreeMap<String, String>) {
            if m.iter().any(|(k, v)| k.contains('\0') || v.contains('\0')) {
                *m = std::mem::take(m)
                    .into_iter()
                    .map(|(mut k, mut v)| {
                        clean(&mut k);
                        clean(&mut v);
                        (k, v)
                    })
                    .collect();
            }
        }
        for s in [
            &mut self.trace_id,
            &mut self.span_id,
            &mut self.parent_span_id,
            &mut self.span_name,
            &mut self.service_name,
        ] {
            clean(s);
        }
        clean_map(&mut self.attributes);
        for e in &mut self.events {
            for s in [&mut e.trace_id, &mut e.span_id, &mut e.event_name] {
                clean(s);
            }
            clean_map(&mut e.attributes);
        }
        self
    }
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
    if let Some(d) = v.get("doubleValue").and_then(Value::as_f64) {
        // Shortest round-trip form without a trailing ".0", as the exporter
        // prints doubles (1.0 -> "1", 0.42 -> "0.42").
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
    if let Some(d) = v.get("doubleValue").and_then(Value::as_f64) {
        // Integral doubles encode without a fraction, as the exporter does.
        return if d.fract() == 0.0 && d.abs() < 1e15 {
            Value::from(d as i64)
        } else {
            Value::from(d)
        };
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

/// A required nanosecond timestamp. OTLP/JSON sends int64 as a string, but a
/// JSON number is tolerated.
fn nano(v: &Value, key: &str) -> Result<i64, ParseError> {
    match &v[key] {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
    .ok_or_else(|| ParseError(format!("{key} missing or not an integer")))
}

/// A required, non-empty id.
fn id(v: &Value, key: &str) -> Result<String, ParseError> {
    match v[key].as_str() {
        Some(s) if !s.is_empty() => Ok(s.to_owned()),
        _ => Err(ParseError(format!("{key} missing"))),
    }
}

/// Parse an OTLP/JSON `ExportTraceServiceRequest` into flat spans (each
/// carrying its events). Resource attributes are folded into every span's map
/// (except `service.name`); the ClickHouse reader folds them the same way, so
/// both paths hash a span identically. A span without ids or with an
/// unreadable time is an error, not a guess.
pub fn parse_traces(req: &Value) -> Result<Vec<RawSpan>, ParseError> {
    let mut spans = Vec::new();
    let list = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    for rs in list(req, "resourceSpans") {
        let mut res_attrs = attributes(rs.get("resource").and_then(|r| r.get("attributes")));
        let service_name = res_attrs.remove("service.name").unwrap_or_default();
        for ss in list(&rs, "scopeSpans") {
            for sp in list(&ss, "spans") {
                let trace_id = id(&sp, "traceId")?;
                let span_id = id(&sp, "spanId")?;
                let mut attrs = res_attrs.clone();
                attrs.extend(attributes(sp.get("attributes")));
                let events = list(&sp, "events")
                    .iter()
                    .map(|e| {
                        Ok(RawEvent {
                            trace_id: trace_id.clone(),
                            span_id: span_id.clone(),
                            event_name: e["name"].as_str().unwrap_or_default().to_owned(),
                            time_unix_nano: nano(e, "timeUnixNano")?,
                            attributes: attributes(e.get("attributes")),
                        })
                    })
                    .collect::<Result<_, ParseError>>()?;
                spans.push(
                    RawSpan {
                        parent_span_id: sp["parentSpanId"].as_str().unwrap_or_default().to_owned(),
                        span_name: sp["name"].as_str().unwrap_or_default().to_owned(),
                        service_name: service_name.clone(),
                        start_unix_nano: nano(&sp, "startTimeUnixNano")?,
                        end_unix_nano: nano(&sp, "endTimeUnixNano")?,
                        trace_id,
                        span_id,
                        attributes: attrs,
                        events,
                    }
                    .without_nul(),
                );
            }
        }
    }
    Ok(spans)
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
    fn doubles_render_like_the_exporter() {
        let d = |x: f64| any_value_to_string(&serde_json::json!({ "doubleValue": x }));
        assert_eq!(d(1.0), "1");
        assert_eq!(d(0.42), "0.42");
        let arr = serde_json::json!({ "arrayValue": { "values": [{"doubleValue": 1.0}, {"doubleValue": 0.5}] } });
        assert_eq!(any_value_to_string(&arr), "[1,0.5]");
    }

    #[test]
    fn spans_without_ids_or_times_are_refused() {
        let req = |span: serde_json::Value| {
            serde_json::json!({
                "resourceSpans": [{ "scopeSpans": [{ "spans": [span] }] }]
            })
        };
        let ok = serde_json::json!({ "traceId": "t", "spanId": "s",
            "startTimeUnixNano": "1", "endTimeUnixNano": "2" });
        assert_eq!(parse_traces(&req(ok.clone())).unwrap().len(), 1);
        for missing in ["traceId", "spanId", "startTimeUnixNano"] {
            let mut bad = ok.clone();
            bad.as_object_mut().unwrap().remove(missing);
            assert!(parse_traces(&req(bad)).is_err(), "{missing}");
        }
        let mut bad = ok;
        bad["endTimeUnixNano"] = "soon".into();
        assert!(parse_traces(&req(bad)).is_err());
    }

    #[test]
    fn nul_characters_become_replacement_characters() {
        let req = serde_json::json!({ "resourceSpans": [{ "scopeSpans": [{ "spans": [{
            "traceId": "t", "spanId": "s", "name": "chat\u{0}m",
            "startTimeUnixNano": "1", "endTimeUnixNano": "2",
            "attributes": [{"key": "check.id", "value": {"stringValue": "bad\u{0}check"}}],
            "events": [{ "name": "e", "timeUnixNano": "2",
                "attributes": [{"key": "k\u{0}", "value": {"stringValue": "v"}}]}]
        }]}]}]});
        let span = parse_traces(&req).unwrap().remove(0);
        assert_eq!(span.span_name, "chat\u{FFFD}m");
        assert_eq!(span.attributes["check.id"], "bad\u{FFFD}check");
        assert!(span.events[0].attributes.contains_key("k\u{FFFD}"));
    }

    #[test]
    fn int_attribute_is_the_bare_digits() {
        assert_eq!(
            any_value_to_string(&serde_json::json!({ "intValue": "12000" })),
            "12000"
        );
    }
}
