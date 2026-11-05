//! The canonical dedup layer, as one suite run against both fact stores: the
//! in-memory store always, Postgres with `DATABASE_URL` and `--ignored`.
//!
//! A fixture sent twice counts once; a conflicting redelivery is quarantined
//! once, with its payload, and the first-seen fact stays authoritative.

use oss_verdict_store::canon::{EventFact, SpanFact};
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::{parse_traces, RawSpan};
use oss_verdict_store::pg::MIGRATOR;
use oss_verdict_store::{
    FactStore, MemFactStore, PgFactStore, SpanPosition, SpanSource, StoreError, TraceFeed,
    UpsertOutcome,
};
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

async fn thread_summary_counts_each_call_once(s: &impl FactStore) {
    ingest(s, &fixture("thread_correction_day3")).await.unwrap();
    for _ in 0..2 {
        ingest(s, &fixture("thread_duplicate_retry")).await.unwrap();
    }
    // A retried model call: two spans, one key, counted once with one call's usage.
    let dup = s.thread_summary("thr_dup").await.unwrap();
    assert_eq!((dup.spans, dup.model_calls), (8, 1));
    assert_eq!((dup.input_tokens, dup.output_tokens), (12000, 1800));
    assert_eq!(dup.models, ["claude-opus-5.5"]);

    let c = s.thread_summary("thr_correction").await.unwrap();
    assert_eq!(c.corrections_after_acceptance, 1);
    assert_eq!(c.events.get("supabuild.acceptance"), Some(&1));
    assert_eq!(c.events.get("supabuild.correction"), Some(&1));
    assert_eq!(c.checks.len(), 1);
    assert_eq!(
        (
            c.checks[0].check_id.as_str(),
            c.checks[0].verdict.as_deref()
        ),
        ("chk_health", Some("pass"))
    );
    assert!(c.first_unix_nano <= c.last_unix_nano);

    let none = s.thread_summary("no-such-thread").await.unwrap();
    assert_eq!((none.spans, none.model_calls, none.events.len()), (0, 0, 0));
}

/// Raw spans in read order, as ClickHouse would page them.
#[derive(Default)]
struct Spans(std::sync::Mutex<Vec<RawSpan>>);

impl Spans {
    fn add(&self, s: RawSpan) {
        let mut v = self.0.lock().unwrap();
        v.push(s);
        v.sort_by(|a, b| {
            (a.start_unix_nano, &a.trace_id, &a.span_id).cmp(&(
                b.start_unix_nano,
                &b.trace_id,
                &b.span_id,
            ))
        });
    }
}

#[async_trait::async_trait]
impl SpanSource for Spans {
    async fn page(
        &self,
        since: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<RawSpan>, StoreError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.start_unix_nano >= since)
            .filter(|s| after.is_none_or(|a| SpanPosition::of(s) > *a))
            .take(limit as usize)
            .cloned()
            .collect())
    }
}

async fn feed_reads_new_and_late_spans(s: &impl FactStore) {
    let source = Spans::default();
    for span in fixture("thread_happy") {
        source.add(span);
    }
    let overlap = 1_000;
    // Pages of two, so a poll reads several pages.
    let mut feed = TraceFeed::new("test", overlap, 2);
    let first = feed.poll(&source, s).await.unwrap();
    assert_eq!(first.spans_inserted, 7);
    let cp = s.get_checkpoint("test").await.unwrap();
    assert_eq!(cp.spans_seen, 7);
    let watermark = cp.watermark_unix_nano;

    // Nothing new: nothing is offered to the store again.
    let again = feed.poll(&source, s).await.unwrap();
    assert_eq!(again, Default::default());

    // A span that arrives late, starting inside the overlap, is read.
    let mut late = model_call(&fixture("thread_happy"));
    late.span_id = "late-inside".into();
    late.start_unix_nano = watermark - overlap / 2;
    source.add(late);
    assert_eq!(feed.poll(&source, s).await.unwrap().spans_inserted, 1);

    // A changed redelivery of a recent span is quarantined, not skipped.
    let mut changed = model_call(&fixture("thread_happy"));
    changed.span_id = "late-inside".into();
    changed.start_unix_nano = watermark - overlap / 2;
    changed
        .attributes
        .insert("supabuild.step.id".into(), "changed".into());
    source
        .0
        .lock()
        .unwrap()
        .retain(|x| x.span_id != "late-inside");
    source.add(changed);
    assert_eq!(feed.poll(&source, s).await.unwrap().spans_quarantined, 1);

    // One that starts before the overlap is not: the overlap must cover how
    // late spans arrive.
    let mut too_late = model_call(&fixture("thread_happy"));
    too_late.span_id = "late-outside".into();
    too_late.start_unix_nano = watermark - overlap * 5;
    source.add(too_late);
    assert_eq!(feed.poll(&source, s).await.unwrap().spans_inserted, 0);
    assert_eq!(s.span_count().await.unwrap(), 8);
}

async fn plain_genai_spans_group_by_conversation(s: &impl FactStore) {
    // A model call from any GenAI instrumentation: no supabuild attributes,
    // only the OTel conversation id.
    let mut call = model_call(&fixture("thread_happy"));
    call.attributes.retain(|k, _| !k.starts_with("supabuild."));
    call.attributes
        .insert("gen_ai.conversation.id".into(), "conv-1".into());
    call.trace_id = "plain-trace".into();
    call.span_id = "plain-span".into();
    ingest(s, &[call]).await.unwrap();
    let c = s.thread_summary("conv-1").await.unwrap();
    assert_eq!((c.spans, c.model_calls), (1, 1));
    assert_eq!(c.models, ["claude-opus-5.5"]);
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
    events_dedup_and_conflicts_are_visible,
    thread_summary_counts_each_call_once,
    feed_reads_new_and_late_spans,
    plain_genai_spans_group_by_conversation
);
