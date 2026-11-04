//! The telemetry fixtures follow the attribute schema. The round trip through
//! the local collector into ClickHouse is not written here yet; it is covered by
//! oss-verdict-store's `roundtrip_clickhouse` test.
use oss_verdict_schema::attrs::{self, REQUIRED_ON_EVERY_SPAN};
use serde_json::Value;
use std::path::PathBuf;

const FIXTURES: &[&str] = &[
    "thread_happy",
    "thread_interruption",
    "thread_correction_day3",
    "thread_failing_check",
    "thread_duplicate_retry",
];

fn load(name: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(format!("{name}.json"));
    serde_json::from_slice(&std::fs::read(&p).unwrap_or_else(|e| panic!("{p:?}: {e}"))).unwrap()
}

fn spans(v: &Value) -> Vec<&Value> {
    v["resourceSpans"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["scopeSpans"].as_array().unwrap())
        .flat_map(|s| s["spans"].as_array().unwrap())
        .collect()
}

fn keys(attrs: &Value) -> Vec<&str> {
    attrs
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["key"].as_str().unwrap())
        .collect()
}

#[test]
fn every_span_and_event_carries_required_attributes() {
    for f in FIXTURES {
        let v = load(f);
        for s in spans(&v) {
            let k = keys(&s["attributes"]);
            for req in REQUIRED_ON_EVERY_SPAN {
                assert!(k.contains(req), "{f}: span {} missing {req}", s["name"]);
            }
            for e in s["events"].as_array().unwrap() {
                assert!(keys(&e["attributes"]).contains(&attrs::supabuild::IDEMPOTENCY_KEY));
            }
        }
    }
}

#[test]
fn happy_thread_has_hierarchy_model_call_and_acceptance() {
    let v = load("thread_happy");
    let names: Vec<&str> = spans(&v)
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    for n in [
        attrs::span::THREAD,
        attrs::span::RUN,
        attrs::span::STEP,
        attrs::span::CHECK,
    ] {
        assert!(names.contains(&n), "missing {n}");
    }
    assert!(names
        .iter()
        .any(|n| n.starts_with(attrs::span::CHAT_PREFIX)));
    let events: Vec<&str> = spans(&v)
        .iter()
        .flat_map(|s| s["events"].as_array().unwrap())
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert!(events.contains(&attrs::event::ACCEPTANCE));
    assert!(events.contains(&attrs::event::CONTRACT_FROZEN));
}

#[test]
fn duplicate_retry_repeats_the_same_idempotency_key() {
    let v = load("thread_duplicate_retry");
    let chat: Vec<String> = spans(&v)
        .iter()
        .filter(|s| {
            s["name"]
                .as_str()
                .unwrap()
                .starts_with(attrs::span::CHAT_PREFIX)
        })
        .map(|s| {
            s["attributes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["key"] == attrs::supabuild::IDEMPOTENCY_KEY)
                .unwrap()["value"]["stringValue"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(chat.len(), 2);
    assert_eq!(chat[0], chat[1]);
}

#[test]
#[ignore = "not written yet; needs the deploy/local stack (OTLP_HTTP_ENDPOINT, CLICKHOUSE_URL). Covered by oss-verdict-store's roundtrip_clickhouse"]
fn fixture_round_trip_through_collector_dedups_retry() {
    let _otlp = std::env::var("OTLP_HTTP_ENDPOINT").expect("OTLP_HTTP_ENDPOINT");
    let _ch = std::env::var("CLICKHOUSE_URL").expect("CLICKHOUSE_URL");
    // 1. POST fixtures/thread_happy.json to {OTLP}/v1/traces.
    // 2. Assert rows in otel_traces with expected attributes.
    // 3. POST thread_duplicate_retry.json; read side counts the model call once.
    panic!("not written yet: see oss-verdict-store's roundtrip_clickhouse test");
}
