//! Real local round-trip (M2 card, outcome 1): fixture OTLP spans are POSTed to
//! the OTel Collector, land in ClickHouse `otel_traces` via the clickhouse
//! exporter, are read back through [`ClickHouseOtelReader`], and are deduped by
//! the canonical fact store.
//!
//! Env-gated: runs only when `OTLP_HTTP_ENDPOINT` and `CLICKHOUSE_URL` are set
//! (as the local stack sets them); otherwise it skips cleanly, matching the
//! other service-backed tests, unless `REQUIRE_CLICKHOUSE=1` (as CI sets it)
//! makes a missing variable a failure. Bring the stack up with
//! `deploy/local/native-up.sh` (native binaries) or docker compose.

use oss_verdict_store::canon::span_payload_hash;
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::RawSpan;
use oss_verdict_store::{
    Checkpoint, ClickHouseOtelReader, FactStore, MemFactStore, ProbeCause, SpanPosition, TraceFeed,
    UpsertOutcome,
};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

struct Env {
    otlp: String,
    clickhouse: String,
}

/// Returns `None` (and prints a skip line) when the stack isn't configured,
/// and fails instead when `REQUIRE_CLICKHOUSE=1`, so a skip cannot pass for
/// a run.
fn env() -> Option<Env> {
    match (
        std::env::var("OTLP_HTTP_ENDPOINT"),
        std::env::var("CLICKHOUSE_URL"),
    ) {
        (Ok(otlp), Ok(clickhouse)) => Some(Env { otlp, clickhouse }),
        _ if std::env::var("REQUIRE_CLICKHOUSE").as_deref() == Ok("1") => {
            panic!("REQUIRE_CLICKHOUSE=1: set OTLP_HTTP_ENDPOINT and CLICKHOUSE_URL")
        }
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

/// Rewrite every span's `traceId` and `verdict.thread.id` so a test run is
/// isolated from previous runs and from other fixtures. Span ids are kept, so
/// the two deliveries in the dedup test share identities.
fn retag(req: &mut Value, trace_id: &str, thread_id: &str) {
    for rs in req["resourceSpans"].as_array_mut().into_iter().flatten() {
        for ss in rs["scopeSpans"].as_array_mut().into_iter().flatten() {
            for sp in ss["spans"].as_array_mut().into_iter().flatten() {
                sp["traceId"] = Value::String(trace_id.into());
                set_attr(&mut sp["attributes"], "verdict.thread.id", thread_id);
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
        chat.attributes.get("verdict.shims").map(String::as_str),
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
                    set_attr_double(&mut sp["attributes"], "verdict.cost.usd", 9.99);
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
            .filter_map(|s| s.attributes.get("verdict.cost.usd").cloned())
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

/// Every span of `req`, in place.
fn spans_mut(req: &mut Value) -> impl Iterator<Item = &mut Value> {
    req["resourceSpans"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .flat_map(|rs| rs["scopeSpans"].as_array_mut().into_iter().flatten())
        .flat_map(|ss| ss["spans"].as_array_mut().into_iter().flatten())
}

/// Move every time in `req` so its first span starts now, as a live span
/// would, away from earlier runs of the same fixture.
fn starting_now(req: &mut Value) {
    let nanos = |v: &Value| v.as_str().unwrap().parse::<i64>().unwrap();
    let first = spans_mut(req)
        .map(|s| nanos(&s["startTimeUnixNano"]))
        .min()
        .unwrap();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    let shift = |v: &mut Value| *v = (nanos(v) + now - first).to_string().into();
    for s in spans_mut(req) {
        shift(&mut s["startTimeUnixNano"]);
        shift(&mut s["endTimeUnixNano"]);
        for e in s["events"].as_array_mut().into_iter().flatten() {
            shift(&mut e["timeUnixNano"]);
        }
    }
}

/// The happy fixture under a trace and thread of its own, starting now.
fn happy_now(prefix: &str) -> (Value, String, String) {
    let suffix = unique_suffix();
    let trace_id = format!(
        "{:0>32}",
        format!("{prefix}{suffix}")
            .chars()
            .take(32)
            .collect::<String>()
    );
    let thread = format!("thr_{prefix}_{suffix}");
    let mut body = load("thread_happy");
    retag(&mut body, &trace_id, &thread);
    starting_now(&mut body);
    (body, trace_id, thread)
}

/// Every position from `since` on, page by page, until past `until`.
async fn walk(
    reader: &ClickHouseOtelReader,
    since: i64,
    until: i64,
    page: u32,
) -> Vec<SpanPosition> {
    let mut seen: Vec<SpanPosition> = Vec::new();
    loop {
        let rows = reader
            .raw_spans_page(since, seen.last(), page)
            .await
            .unwrap();
        let done = (rows.len() as u32) < page
            || rows
                .last()
                .is_some_and(|r| r.position.end_unix_nano > until);
        seen.extend(rows.into_iter().map(|r| r.position));
        if done {
            return seen;
        }
    }
}

#[tokio::test]
async fn pages_come_back_in_order_and_the_feed_reads_them() {
    let Some(env) = env() else { return };
    let reader = ClickHouseOtelReader::from_url(&env.clickhouse, "otel").unwrap();
    let (body, trace_id, thread) = happy_now("ef");
    post_traces(&env.otlp, &body).await;
    assert_eq!(poll_spans(&reader, &thread, 7).await.len(), 7);

    let sent = oss_verdict_store::otlp::parse_traces(&body).unwrap();
    let first = sent.iter().map(|s| s.end_unix_nano).min().unwrap();
    let last = sent.iter().map(|s| s.end_unix_nano).max().unwrap();
    let seen = walk(&reader, first, last, 2).await;
    // Identical copies of a row share a position.
    assert!(
        seen.windows(2).all(|w| w[0] <= w[1]),
        "pages follow on in position order"
    );
    let ours: Vec<&str> = seen
        .iter()
        .filter(|p| p.trace_id == trace_id)
        .map(|p| p.span_id.as_str())
        .collect();
    let mut expected: Vec<&RawSpan> = sent.iter().collect();
    expected.sort_by_key(|s| (s.end_unix_nano, s.span_id.clone()));
    assert_eq!(
        ours,
        expected
            .iter()
            .map(|s| s.span_id.as_str())
            .collect::<Vec<_>>()
    );

    // A feed reads them into the fact store.
    let facts = MemFactStore::new();
    let from = Checkpoint {
        watermark_unix_nano: first,
        ..Default::default()
    };
    facts.set_checkpoint("roundtrip", &from).await.unwrap();
    let mut feed = TraceFeed::new("roundtrip", 0, 2);
    feed.poll(&reader, &facts, i64::MAX).await.unwrap();
    let summary = facts.thread_summary(&thread).await.unwrap();
    assert_eq!((summary.spans, summary.model_calls), (7, 1));
}

#[tokio::test]
async fn both_versions_of_a_span_are_read_across_a_page_boundary() {
    let Some(env) = env() else { return };
    let reader = ClickHouseOtelReader::from_url(&env.clickhouse, "otel").unwrap();
    let (body, trace_id, thread) = happy_now("bd");
    // The chat span again, ending at the same time, with another cost.
    let mut conflicting = body.clone();
    for s in spans_mut(&mut conflicting) {
        if s["name"].as_str().unwrap_or("").starts_with("chat ") {
            set_attr_double(&mut s["attributes"], "verdict.cost.usd", 9.99);
        }
    }
    post_traces(&env.otlp, &body).await;
    post_traces(&env.otlp, &conflicting).await;
    assert_eq!(poll_spans(&reader, &thread, 14).await.len(), 14);

    // Pages of one: every page ends between the two versions.
    let sent = oss_verdict_store::otlp::parse_traces(&body).unwrap();
    let first = sent.iter().map(|s| s.end_unix_nano).min().unwrap();
    let facts = read_pages_of_one(&reader, first).await;
    assert_eq!(facts.thread_summary(&thread).await.unwrap().spans, 7);
    // Only this test's conflicts: the feed reads every row from `first` on.
    let ours = facts
        .span_conflicts()
        .await
        .unwrap()
        .into_iter()
        .filter(|c| c.trace_id == trace_id)
        .count();
    assert_eq!(ours, 1);
}

/// Read every row from `first` on with pages of one, into a fresh store.
async fn read_pages_of_one(reader: &ClickHouseOtelReader, first: i64) -> MemFactStore {
    let facts = MemFactStore::new();
    let from = Checkpoint {
        watermark_unix_nano: first,
        ..Default::default()
    };
    facts.set_checkpoint("pages-of-one", &from).await.unwrap();
    let mut feed = TraceFeed::new("pages-of-one", 0, 1);
    feed.poll(reader, &facts, i64::MAX).await.unwrap();
    facts
}

#[tokio::test]
async fn a_version_that_differs_only_in_an_event_is_read_across_a_page_boundary() {
    let Some(env) = env() else { return };
    let reader = ClickHouseOtelReader::from_url(&env.clickhouse, "otel").unwrap();
    let (body, _, thread) = happy_now("a1");
    let mut changed = body.clone();
    let mut done = false;
    for s in spans_mut(&mut changed) {
        if let Some(e) = s["events"].as_array_mut().and_then(|a| a.first_mut()) {
            e["attributes"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({"key": "extra", "value": {"stringValue": "x"}}));
            done = true;
            break;
        }
    }
    assert!(done, "the fixture has an event");
    post_traces(&env.otlp, &body).await;
    post_traces(&env.otlp, &changed).await;
    assert_eq!(poll_spans(&reader, &thread, 14).await.len(), 14);
    let sent = oss_verdict_store::otlp::parse_traces(&body).unwrap();
    let first = sent.iter().map(|s| s.end_unix_nano).min().unwrap();
    let facts = read_pages_of_one(&reader, first).await;
    // Only this test's event: the feed reads every row from `first` on.
    let event = oss_verdict_store::otlp::parse_traces(&changed)
        .unwrap()
        .into_iter()
        .find_map(|s| s.events.into_iter().next())
        .unwrap();
    let id = oss_verdict_store::canon::stable_event_id(&event);
    let ours = facts
        .event_conflicts()
        .await
        .unwrap()
        .into_iter()
        .filter(|c| c.event_id == id)
        .count();
    assert_eq!(ours, 1);
}

#[tokio::test]
async fn a_version_that_differs_only_in_its_resource_is_read_across_a_page_boundary() {
    let Some(env) = env() else { return };
    let reader = ClickHouseOtelReader::from_url(&env.clickhouse, "otel").unwrap();
    let (body, trace_id, thread) = happy_now("b2");
    let mut changed = body.clone();
    for rs in changed["resourceSpans"].as_array_mut().unwrap() {
        let attrs = rs["resource"]["attributes"].as_array_mut().unwrap();
        attrs.push(serde_json::json!({"key": "host.name", "value": {"stringValue": "other"}}));
    }
    post_traces(&env.otlp, &body).await;
    post_traces(&env.otlp, &changed).await;
    assert_eq!(poll_spans(&reader, &thread, 14).await.len(), 14);
    let sent = oss_verdict_store::otlp::parse_traces(&body).unwrap();
    let first = sent.iter().map(|s| s.end_unix_nano).min().unwrap();
    let facts = read_pages_of_one(&reader, first).await;
    let ours = facts
        .span_conflicts()
        .await
        .unwrap()
        .into_iter()
        .filter(|c| c.trace_id == trace_id)
        .count();
    assert_eq!(ours, sent.len());
}

#[tokio::test]
async fn a_span_as_long_as_the_longest_read_is_read_on_any_page() {
    let Some(env) = env() else { return };
    // The fixture's spans last 5 s each.
    let reader = ClickHouseOtelReader::from_url(&env.clickhouse, "otel")
        .unwrap()
        .with_max_span(5_000_000_000);
    let (body, _, thread) = happy_now("c3");
    post_traces(&env.otlp, &body).await;
    assert_eq!(poll_spans(&reader, &thread, 7).await.len(), 7);
    let sent = oss_verdict_store::otlp::parse_traces(&body).unwrap();
    assert!(sent
        .iter()
        .all(|s| s.end_unix_nano - s.start_unix_nano == 5_000_000_000));
    let first = sent.iter().map(|s| s.end_unix_nano).min().unwrap();
    let facts = read_pages_of_one(&reader, first).await;
    assert_eq!(facts.thread_summary(&thread).await.unwrap().spans, 7);
}

#[tokio::test]
async fn a_threads_spans_are_found_as_the_parsers_find_its_thread() {
    let Some(env) = env() else { return };
    let reader = ClickHouseOtelReader::from_url(&env.clickhouse, "otel").unwrap();
    let suffix = unique_suffix();
    let thread = format!("thr_lookup_{suffix}");
    let other = format!("thr_other_{suffix}");
    let trace_id = format!(
        "{:0>32}",
        format!("1f{suffix}").chars().take(32).collect::<String>()
    );
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    let attr = |k: &str, v: &str| serde_json::json!({"key": k, "value": {"stringValue": v}});
    let span = |id: &str, attrs: Vec<Value>| {
        serde_json::json!({
            "traceId": trace_id, "spanId": format!("{id:0>16}"), "name": "step",
            "startTimeUnixNano": now.to_string(), "endTimeUnixNano": (now + 1).to_string(),
            "attributes": attrs
        })
    };
    let resource = |attrs: Vec<Value>, spans: Vec<Value>| {
        serde_json::json!({
            "resource": {"attributes": attrs},
            "scopeSpans": [{"spans": spans}]
        })
    };
    let body = serde_json::json!({ "resourceSpans": [
        // The thread on the resource, or as the conversation: found.
        resource(vec![attr("verdict.thread.id", &thread)], vec![span("a1", vec![])]),
        resource(vec![], vec![span("b2", vec![attr("gen_ai.conversation.id", &thread)])]),
        // The span's own thread wins over the resource's, and a thread wins
        // over a conversation: not found.
        resource(
            vec![attr("verdict.thread.id", &thread)],
            vec![span("c3", vec![attr("verdict.thread.id", &other)])],
        ),
        resource(
            vec![attr("verdict.thread.id", &other)],
            vec![span("d4", vec![attr("gen_ai.conversation.id", &thread)])],
        ),
        // No thread at all, and an empty value: no thread's span.
        resource(vec![], vec![span("e5", vec![attr("note", "")])]),
    ]});
    post_traces(&env.otlp, &body).await;
    // Wait for every row, then look the thread up.
    let deadline = Instant::now() + Duration::from_secs(30);
    while reader.raw_spans_for_thread(&other).await.unwrap().len() < 2 && Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let mut found: Vec<String> = reader
        .raw_spans_for_thread(&thread)
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.span_id)
        .collect();
    found.sort();
    assert_eq!(found, ["00000000000000a1", "00000000000000b2"]);
    // An empty id names no thread, though spans with neither attribute (as
    // e5) have an empty one.
    assert!(reader.raw_spans_for_thread("").await.unwrap().is_empty());
}

#[tokio::test]
async fn probe_tells_refused_access_from_not_readable_yet() {
    let Some(env) = env() else { return };
    let probe = |url: String, db: &'static str| async move {
        ClickHouseOtelReader::from_url(&url, db)
            .unwrap()
            .probe()
            .await
    };
    assert_eq!(probe(env.clickhouse.clone(), "otel").await, Ok(()));

    let wrong_db = probe(env.clickhouse.clone(), "no_such_database")
        .await
        .unwrap_err();
    assert_eq!(wrong_db.cause(), ProbeCause::NoDatabase);
    // A database without the table: ClickHouse's own `system` has none.
    let no_table = probe(env.clickhouse.clone(), "system").await.unwrap_err();
    assert_eq!(no_table.cause(), ProbeCause::NoTable);

    let (scheme, rest) = env.clickhouse.split_once("://").unwrap();
    let (user, host) = match rest.split_once('@') {
        Some((creds, host)) => (creds.split(':').next().unwrap(), host),
        None => ("default", rest),
    };
    let wrong_password = probe(format!("{scheme}://{user}:not-the-password@{host}"), "otel")
        .await
        .unwrap_err();
    assert!(wrong_password.access_refused(), "{wrong_password}");

    let closed = probe("http://127.0.0.1:1".into(), "otel")
        .await
        .unwrap_err();
    assert_eq!(closed.cause(), ProbeCause::Unreachable);
}
