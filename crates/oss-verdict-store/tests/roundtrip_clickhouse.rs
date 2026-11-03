//! Real local round-trip (M2 card, outcome 1): fixture OTLP spans are POSTed to
//! the OTel Collector, land in ClickHouse `otel_traces` via the clickhouse
//! exporter, are read back through [`ClickHouseOtelReader`], and are deduped by
//! the canonical fact store.
//!
//! Env-gated: runs only when `OTLP_HTTP_ENDPOINT` and `CLICKHOUSE_URL` are set
//! (as the local stack sets them); otherwise it skips cleanly, matching the
//! other service-backed tests. Bring the stack up with
//! `deploy/local/native-up.sh` (native binaries) or docker compose.

use oss_verdict_store::canon::span_payload_hash;
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::RawSpan;
use oss_verdict_store::{ClickHouseOtelReader, FactStore, MemFactStore, UpsertOutcome};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

struct Env {
    otlp: String,
    clickhouse: String,
}

/// Returns `None` (and prints a skip line) when the stack isn't configured.
fn env() -> Option<Env> {
    match (
        std::env::var("OTLP_HTTP_ENDPOINT"),
        std::env::var("CLICKHOUSE_URL"),
    ) {
        (Ok(otlp), Ok(clickhouse)) => Some(Env { otlp, clickhouse }),
        _ => {
            eprintln!("skip: set OTLP_HTTP_ENDPOINT and CLICKHOUSE_URL to run the round-trip");
            None
        }
    }
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{:x}{:x}", std::process::id(), nanos)
}

fn load(name: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(format!("{name}.json"));
    serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap()
}

/// Rewrite every span's `traceId` and `supabuild.thread.id` so a test run is
/// isolated from previous runs and from other fixtures. Span ids are kept, so
/// the two deliveries in the dedup test share identities.
fn retag(req: &mut Value, trace_id: &str, thread_id: &str) {
    for rs in req["resourceSpans"].as_array_mut().into_iter().flatten() {
        for ss in rs["scopeSpans"].as_array_mut().into_iter().flatten() {
            for sp in ss["spans"].as_array_mut().into_iter().flatten() {
                sp["traceId"] = Value::String(trace_id.into());
                set_attr(&mut sp["attributes"], "supabuild.thread.id", thread_id);
            }
        }
    }
}

fn set_attr(attrs: &mut Value, key: &str, val: &str) {
    if let Some(arr) = attrs.as_array_mut() {
        for kv in arr.iter_mut() {
            if kv["key"] == Value::String(key.into()) {
                kv["value"] = serde_json::json!({ "stringValue": val });
                return;
            }
        }
    }
}

async fn post_traces(otlp: &str, body: &Value) {
    let resp = reqwest::Client::new()
        .post(format!("{otlp}/v1/traces"))
        .header("content-type", "application/json")
        .body(serde_json::to_vec(body).unwrap())
        .send()
        .await
        .expect("POST /v1/traces");
    assert!(
        resp.status().is_success(),
        "collector rejected: {:?}",
        resp.status()
    );
}

/// Poll ClickHouse until at least `min` raw rows for the thread are visible.
async fn poll_spans(reader: &ClickHouseOtelReader, thread: &str, min: usize) -> Vec<RawSpan> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let rows = reader
            .raw_spans_for_thread(thread)
            .await
            .unwrap_or_default();
        if rows.len() >= min || Instant::now() > deadline {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[tokio::test]
async fn fixture_round_trip_through_collector_dedups_retry() {
    let Some(env) = env() else { return };
    let reader = ClickHouseOtelReader::from_url(&env.clickhouse, "otel").unwrap();

    let suffix = unique_suffix();
    let trace_id = format!(
        "{:0>32}",
        format!("ab{suffix}").chars().take(32).collect::<String>()
    );
    let thread = format!("thr_happy_{suffix}");

    // Send the happy thread twice (at-least-once redelivery of identical spans).
    let mut body = load("thread_happy");
    retag(&mut body, &trace_id, &thread);
    post_traces(&env.otlp, &body).await;
    post_traces(&env.otlp, &body).await;

    // Both deliveries must be visible as raw rows: 2 x 7 = 14, undeduped.
    let raw = poll_spans(&reader, &thread, 14).await;
    assert!(
        raw.len() >= 14,
        "expected >=14 undeduped raw rows in otel_traces, got {}",
        raw.len()
    );

    // The canonical fact store collapses them to 7 spans, 1 model call.
    let store = MemFactStore::new();
    let stats = ingest(&store, &raw).await.unwrap();
    assert_eq!(store.span_count().await.unwrap(), 7, "deduped span count");
    assert_eq!(store.model_call_count().await.unwrap(), 1, "one model call");
    assert!(
        stats.spans_duplicate >= 7,
        "redeliveries seen as duplicates"
    );
    assert!(store.span_conflicts().await.unwrap().is_empty());

    // Spot-check that attributes survived the round-trip into ClickHouse.
    let chat = raw
        .iter()
        .find(|s| s.span_name.starts_with("chat "))
        .expect("chat span present");
    assert_eq!(
        chat.attributes
            .get("gen_ai.provider.name")
            .map(String::as_str),
        Some("anthropic")
    );
    assert_eq!(
        chat.attributes
            .get("gen_ai.usage.input_tokens")
            .map(String::as_str),
        Some("12000")
    );
    assert_eq!(
        chat.attributes.get("supabuild.shims").map(String::as_str),
        Some(r#"["shim_a","shim_b"]"#)
    );

    // Read back from ClickHouse, every span and event hashes exactly as the
    // OTLP that was sent: same attributes, same nanosecond times.
    let sent = oss_verdict_store::otlp::parse_traces(&body).unwrap();
    for s in &sent {
        let back = raw
            .iter()
            .find(|r| r.span_id == s.span_id)
            .expect("span read back");
        assert_eq!(back, s, "span {} differs after the round trip", s.span_name);
        assert_eq!(span_payload_hash(back), span_payload_hash(s));
    }
    assert!(
        sent.iter().any(|s| !s.events.is_empty()),
        "fixture has events"
    );
}

#[tokio::test]
async fn conflicting_payload_round_trips_to_quarantine() {
    let Some(env) = env() else { return };
    let reader = ClickHouseOtelReader::from_url(&env.clickhouse, "otel").unwrap();

    let suffix = unique_suffix();
    let trace_id = format!(
        "{:0>32}",
        format!("cd{suffix}").chars().take(32).collect::<String>()
    );
    let thread = format!("thr_conflict_{suffix}");

    // First delivery.
    let mut body = load("thread_happy");
    retag(&mut body, &trace_id, &thread);
    post_traces(&env.otlp, &body).await;

    // Second delivery: same identities, but the model-call span's cost differs.
    let mut conflicting = body.clone();
    for rs in conflicting["resourceSpans"].as_array_mut().unwrap() {
        for ss in rs["scopeSpans"].as_array_mut().unwrap() {
            for sp in ss["spans"].as_array_mut().unwrap() {
                if sp["name"].as_str().unwrap_or("").starts_with("chat ") {
                    set_attr_double(&mut sp["attributes"], "supabuild.cost.usd", 9.99);
                }
            }
        }
    }
    post_traces(&env.otlp, &conflicting).await;

    // Wait until both the original chat row and the conflicting one are present.
    let deadline = Instant::now() + Duration::from_secs(30);
    let raw = loop {
        let rows = reader
            .raw_spans_for_thread(&thread)
            .await
            .unwrap_or_default();
        let costs: std::collections::HashSet<_> = rows
            .iter()
            .filter(|s| s.span_name.starts_with("chat "))
            .filter_map(|s| s.attributes.get("supabuild.cost.usd").cloned())
            .collect();
        if costs.len() >= 2 || Instant::now() > deadline {
            break rows;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };

    let store = MemFactStore::new();
    let mut quarantined = 0;
    for s in &raw {
        let fact = oss_verdict_store::canon::SpanFact::from_raw(s);
        if store.upsert_span(&fact).await.unwrap() == UpsertOutcome::Quarantined {
            quarantined += 1;
        }
        for e in &s.events {
            let ef = oss_verdict_store::canon::EventFact::from_raw(e, fact.thread_id.clone());
            store.upsert_event(&ef).await.unwrap();
        }
    }
    assert_eq!(
        quarantined, 1,
        "the conflicting chat payload is quarantined"
    );
    let conflicts = store.span_conflicts().await.unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_ne!(
        conflicts[0].existing_payload_hash,
        conflicts[0].conflicting_payload_hash
    );
}

fn set_attr_double(attrs: &mut Value, key: &str, val: f64) {
    if let Some(arr) = attrs.as_array_mut() {
        for kv in arr.iter_mut() {
            if kv["key"] == Value::String(key.into()) {
                kv["value"] = serde_json::json!({ "doubleValue": val });
                return;
            }
        }
    }
}
