//! Canonical dedup layer, in-memory (always runs; no services needed).
//!
//! Covers the two outcomes the M2 card calls out: the same fixture sent twice
//! counts once, and a conflicting duplicate is quarantined and visible.

use oss_verdict_store::canon::SpanFact;
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::{parse_traces, RawSpan};
use oss_verdict_store::{Checkpoint, FactStore, MemFactStore, UpsertOutcome};
use std::path::PathBuf;

fn fixture(name: &str) -> Vec<RawSpan> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(format!("{name}.json"));
    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&p).unwrap_or_else(|e| panic!("{p:?}: {e}")))
            .unwrap();
    parse_traces(&v)
}

#[tokio::test]
async fn same_fixture_sent_twice_counts_once() {
    let spans = fixture("thread_happy");
    let store = MemFactStore::new();

    let first = ingest(&store, &spans).await.unwrap();
    assert_eq!(first.spans_inserted, 7);
    assert_eq!(first.spans_quarantined, 0);

    // Second, identical delivery: every span is a harmless duplicate.
    let second = ingest(&store, &spans).await.unwrap();
    assert_eq!(second.spans_inserted, 0);
    assert_eq!(second.spans_duplicate, 7);
    assert_eq!(second.spans_quarantined, 0);

    assert_eq!(store.span_count().await.unwrap(), 7);
    assert_eq!(store.model_call_count().await.unwrap(), 1);
    assert!(store.span_conflicts().await.unwrap().is_empty());
}

#[tokio::test]
async fn conflicting_duplicate_is_quarantined_and_visible() {
    let spans = fixture("thread_happy");
    let store = MemFactStore::new();
    ingest(&store, &spans).await.unwrap();

    // Re-send the model-call span with the same identity but a changed payload
    // (a different cost): this must be quarantined, not silently overwritten.
    let mut conflicting = spans
        .iter()
        .find(|s| s.span_name.starts_with("chat "))
        .cloned()
        .unwrap();
    let original = SpanFact::from_raw(&conflicting);
    conflicting
        .attributes
        .insert("supabuild.cost.usd".into(), "9.99".into());
    let fact = SpanFact::from_raw(&conflicting);

    assert_eq!(
        store.upsert_span(&fact).await.unwrap(),
        UpsertOutcome::Quarantined
    );

    // The first-seen fact stays authoritative; the conflict is listed.
    assert_eq!(store.span_count().await.unwrap(), 7);
    let conflicts = store.span_conflicts().await.unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].span_id, original.span_id);
    assert_eq!(conflicts[0].existing_payload_hash, original.payload_hash);
    assert_ne!(conflicts[0].conflicting_payload_hash, original.payload_hash);
}

#[tokio::test]
async fn retried_model_call_two_span_ids_one_key_counts_once() {
    // thread_duplicate_retry has two `chat` spans with distinct span ids but
    // the same supabuild.idempotency_key: two facts, one logical model call.
    let spans = fixture("thread_duplicate_retry");
    let store = MemFactStore::new();
    ingest(&store, &spans).await.unwrap();

    assert_eq!(store.span_count().await.unwrap(), 8);
    assert_eq!(store.model_call_count().await.unwrap(), 1);
}

#[tokio::test]
async fn semantic_events_dedup_on_stable_ids() {
    // Two interruption events (question + answer) share a span; redelivery of
    // the whole fixture must not duplicate them.
    let spans = fixture("thread_interruption");
    let store = MemFactStore::new();

    let first = ingest(&store, &spans).await.unwrap();
    // contract.frozen + 2 interruptions + acceptance = 4 events.
    assert_eq!(first.events_inserted, 4);

    let second = ingest(&store, &spans).await.unwrap();
    assert_eq!(second.events_inserted, 0);
    assert_eq!(second.events_duplicate, 4);
    assert_eq!(second.events_quarantined, 0);
}

#[tokio::test]
async fn overlapping_rescan_is_idempotent() {
    let spans = fixture("thread_happy");
    let store = MemFactStore::new();
    ingest(&store, &spans).await.unwrap();

    // Advance the checkpoint, then rescan an overlapping window (the same
    // spans arrive again). The insert-only store makes the overlap a no-op.
    store
        .set_checkpoint(
            "clickhouse:otel_traces",
            &Checkpoint {
                watermark_unix_nano: 1793300009000000000,
                overlap_nanos: 60_000_000_000,
                spans_seen: 7,
                events_seen: 2,
                conflicts_seen: 0,
            },
        )
        .await
        .unwrap();

    let rescan = ingest(&store, &spans).await.unwrap();
    assert_eq!(rescan.spans_inserted, 0);
    assert_eq!(rescan.spans_duplicate, 7);
    assert_eq!(store.span_count().await.unwrap(), 7);

    let cp = store
        .get_checkpoint("clickhouse:otel_traces")
        .await
        .unwrap();
    assert_eq!(cp.watermark_unix_nano, 1793300009000000000);
    assert_eq!(cp.overlap_nanos, 60_000_000_000);
}
