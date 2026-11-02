//! The canonical dedup layer, as one suite run against both fact stores: the
//! in-memory store always, Postgres with `DATABASE_URL` and `--ignored`.
//!
//! A fixture sent twice counts once; a conflicting redelivery is quarantined
//! once, with its payload, and the first-seen fact stays authoritative.

use oss_verdict_store::canon::{EventFact, SpanFact};
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::{parse_traces, RawSpan};
use oss_verdict_store::pg::MIGRATOR;
use oss_verdict_store::{FactStore, MemFactStore, PgFactStore, UpsertOutcome};
use std::path::PathBuf;

fn fixture(name: &str) -> Vec<RawSpan> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(format!("{name}.json"));
    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&p).unwrap_or_else(|e| panic!("{p:?}: {e}")))
            .unwrap();
    parse_traces(&v).unwrap()
}

fn model_call(spans: &[RawSpan]) -> RawSpan {
    spans
        .iter()
        .find(|s| s.span_name.starts_with("chat "))
        .cloned()
        .unwrap()
}

async fn redelivery_counts_once(s: &impl FactStore) {
    let spans = fixture("thread_happy");
    let first = ingest(s, &spans).await.unwrap();
    assert_eq!((first.spans_inserted, first.spans_quarantined), (7, 0));
    let second = ingest(s, &spans).await.unwrap();
    assert_eq!((second.spans_inserted, second.spans_duplicate), (0, 7));
    assert_eq!(s.span_count().await.unwrap(), 7);
    assert_eq!(s.model_call_count().await.unwrap(), 1);
    assert!(s.span_conflicts().await.unwrap().is_empty());
}

async fn conflict_is_quarantined_once(s: &impl FactStore) {
    let spans = fixture("thread_happy");
    ingest(s, &spans).await.unwrap();
    let mut changed = model_call(&spans);
    let original = SpanFact::from_raw(&changed);
    changed
        .attributes
        .insert("supabuild.cost.usd".into(), "9.99".into());
    let fact = SpanFact::from_raw(&changed);

    assert_eq!(
        s.upsert_span(&fact).await.unwrap(),
        UpsertOutcome::Quarantined
    );
    // Seeing the same conflict again (a rescan) does not quarantine it twice.
    assert_eq!(
        s.upsert_span(&fact).await.unwrap(),
        UpsertOutcome::DuplicateIdentical
    );
    assert_eq!(s.span_count().await.unwrap(), 7);
    let conflicts = s.span_conflicts().await.unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].existing_payload_hash, original.payload_hash);
    assert_eq!(conflicts[0].conflicting_payload_hash, fact.payload_hash);
}

async fn retry_counts_once_and_keyless_calls_count(s: &impl FactStore) {
    // Two `chat` spans, distinct span ids, one idempotency key: one call.
    let spans = fixture("thread_duplicate_retry");
    ingest(s, &spans).await.unwrap();
    assert_eq!(s.span_count().await.unwrap(), 8);
    assert_eq!(s.model_call_count().await.unwrap(), 1);

    // A model call with no key still counts, once per span.
    let mut keyless = model_call(&spans);
    keyless.span_id = "keyless".into();
    keyless.attributes.remove("supabuild.idempotency_key");
    ingest(s, &[keyless]).await.unwrap();
    assert_eq!(s.model_call_count().await.unwrap(), 2);
}

async fn events_dedup_and_conflicts_are_visible(s: &impl FactStore) {
    let spans = fixture("thread_interruption");
    // contract.frozen + 2 interruptions + acceptance = 4 events.
    assert_eq!(ingest(s, &spans).await.unwrap().events_inserted, 4);
    let again = ingest(s, &spans).await.unwrap();
    assert_eq!((again.events_inserted, again.events_duplicate), (0, 4));

    let span = spans.iter().find(|s| !s.events.is_empty()).unwrap();
    let mut changed = span.events[0].clone();
    changed.attributes.insert("extra".into(), "x".into());
    let fact = EventFact::from_raw(&changed, None);
    assert_eq!(
        s.upsert_event(&fact).await.unwrap(),
        UpsertOutcome::Quarantined
    );
    assert_eq!(
        s.upsert_event(&fact).await.unwrap(),
        UpsertOutcome::DuplicateIdentical
    );
    let conflicts = s.event_conflicts().await.unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].event_id, fact.event_id);

    // Two keyless events with one name on one span are two events.
    let mut a = changed.clone();
    a.attributes.clear();
    let mut b = a.clone();
    b.time_unix_nano += 1;
    for e in [&a, &b] {
        let f = EventFact::from_raw(e, None);
        assert_eq!(s.upsert_event(&f).await.unwrap(), UpsertOutcome::Inserted);
    }
}

macro_rules! suite {
    ($($case:ident),*) => {
        mod mem {
            use super::*;
            $(#[tokio::test]
            async fn $case() {
                super::$case(&MemFactStore::new()).await;
            })*
        }
        mod pg {
            use super::*;
            $(#[sqlx::test(migrator = "MIGRATOR")]
            #[ignore = "needs Postgres via DATABASE_URL"]
            async fn $case(pool: sqlx::PgPool) {
                super::$case(&PgFactStore::from_pool(pool)).await;
            })*
        }
    };
}

suite!(
    redelivery_counts_once,
    conflict_is_quarantined_once,
    retry_counts_once_and_keyless_calls_count,
    events_dedup_and_conflicts_are_visible
);
