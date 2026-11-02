//! The same dedup guarantees against a real Postgres `PgFactStore`.
//!
//! `#[sqlx::test]` provisions a throwaway database per test, so these run only
//! with `DATABASE_URL` set (otherwise sqlx skips them) — matching the existing
//! DB-backed contract tests.

use oss_verdict_store::canon::SpanFact;
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::{parse_traces, RawSpan};
use oss_verdict_store::{Checkpoint, FactStore, PgFactStore};
use sqlx::PgPool;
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

#[sqlx::test(migrations = "./migrations")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn same_fixture_twice_counts_once_pg(pool: PgPool) {
    let store = PgFactStore::from_pool(pool);
    let spans = fixture("thread_happy");

    let first = ingest(&store, &spans).await.unwrap();
    assert_eq!(first.spans_inserted, 7);

    let second = ingest(&store, &spans).await.unwrap();
    assert_eq!(second.spans_inserted, 0);
    assert_eq!(second.spans_duplicate, 7);

    assert_eq!(store.span_count().await.unwrap(), 7);
    assert_eq!(store.model_call_count().await.unwrap(), 1);
    assert!(store.span_conflicts().await.unwrap().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn conflicting_duplicate_is_quarantined_pg(pool: PgPool) {
    let store = PgFactStore::from_pool(pool);
    let spans = fixture("thread_happy");
    ingest(&store, &spans).await.unwrap();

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
        oss_verdict_store::UpsertOutcome::Quarantined
    );
    assert_eq!(store.span_count().await.unwrap(), 7); // original untouched
    let conflicts = store.span_conflicts().await.unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].span_id, original.span_id);
    assert_eq!(conflicts[0].existing_payload_hash, original.payload_hash);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn retried_model_call_counts_once_pg(pool: PgPool) {
    let store = PgFactStore::from_pool(pool);
    ingest(&store, &fixture("thread_duplicate_retry"))
        .await
        .unwrap();
    assert_eq!(store.span_count().await.unwrap(), 8);
    assert_eq!(store.model_call_count().await.unwrap(), 1);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn checkpoint_roundtrips_pg(pool: PgPool) {
    let store = PgFactStore::from_pool(pool);
    assert_eq!(
        store.get_checkpoint("src").await.unwrap(),
        Checkpoint::default()
    );
    let cp = Checkpoint {
        watermark_unix_nano: 1793300009000000000,
        overlap_nanos: 60_000_000_000,
        spans_seen: 7,
        events_seen: 4,
        conflicts_seen: 0,
    };
    store.set_checkpoint("src", &cp).await.unwrap();
    assert_eq!(store.get_checkpoint("src").await.unwrap(), cp);
    // Upsert path: advancing the watermark updates in place.
    let cp2 = Checkpoint {
        watermark_unix_nano: cp.watermark_unix_nano + 1,
        ..cp.clone()
    };
    store.set_checkpoint("src", &cp2).await.unwrap();
    assert_eq!(store.get_checkpoint("src").await.unwrap(), cp2);
}
