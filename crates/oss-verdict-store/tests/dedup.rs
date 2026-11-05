//! The canonical dedup layer, as one suite run against both fact stores: the
//! in-memory store always, Postgres with `DATABASE_URL` and `--ignored`.
//!
//! A fixture sent twice counts once; a conflicting redelivery is quarantined
//! once, with its payload, and the first-seen fact stays authoritative.

use oss_verdict_store::canon::{EventFact, SpanFact};
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::{parse_traces, RawEvent, RawSpan};
use oss_verdict_store::pg::MIGRATOR;
use oss_verdict_store::{
    FactStore, MemFactStore, PageRow, PgFactStore, SpanPosition, SpanSource, StoreError, TraceFeed,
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

/// Rows in read order (by when each span ended), as ClickHouse pages them.
#[derive(Default)]
struct Rows(std::sync::Mutex<Vec<PageRow>>);

impl Rows {
    fn add(&self, s: RawSpan) {
        self.push(PageRow {
            position: SpanPosition::of(&s),
            span: Ok(s),
        });
    }
    fn push(&self, row: PageRow) {
        let mut v = self.0.lock().unwrap();
        v.retain(|r| {
            r.position.trace_id != row.position.trace_id
                || r.position.span_id != row.position.span_id
        });
        v.push(row);
        v.sort_by(|a, b| a.position.cmp(&b.position));
    }
}

#[async_trait::async_trait]
impl SpanSource for Rows {
    async fn page(
        &self,
        since: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<PageRow>, StoreError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.position.end_unix_nano >= since)
            .filter(|r| after.is_none_or(|a| r.position > *a))
            .take(limit as usize)
            .cloned()
            .collect())
    }
}

/// A store that refuses one span: as an outage `times` times, or as a fault
/// for ever.
struct Refusing<'a, S> {
    inner: &'a S,
    span_id: &'static str,
    outage_times: std::sync::atomic::AtomicI32,
}

#[async_trait::async_trait]
impl<S: FactStore> FactStore for Refusing<'_, S> {
    async fn upsert_span(&self, f: &SpanFact) -> Result<UpsertOutcome, StoreError> {
        if f.span_id == self.span_id {
            if self
                .outage_times
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst)
                > 0
            {
                return Err(StoreError::Unavailable("connection reset".into()));
            }
            if self.outage_times.load(std::sync::atomic::Ordering::SeqCst) < -100 {
                return Err(StoreError::Internal("invalid byte sequence".into()));
            }
        }
        self.inner.upsert_span(f).await
    }
    async fn upsert_event(&self, f: &EventFact) -> Result<UpsertOutcome, StoreError> {
        self.inner.upsert_event(f).await
    }
    async fn span_count(&self) -> Result<i64, StoreError> {
        self.inner.span_count().await
    }
    async fn model_call_count(&self) -> Result<i64, StoreError> {
        self.inner.model_call_count().await
    }
    async fn span_conflicts(&self) -> Result<Vec<oss_verdict_store::SpanConflict>, StoreError> {
        self.inner.span_conflicts().await
    }
    async fn event_conflicts(&self) -> Result<Vec<oss_verdict_store::EventConflict>, StoreError> {
        self.inner.event_conflicts().await
    }
    async fn get_checkpoint(
        &self,
        source: &str,
    ) -> Result<oss_verdict_store::Checkpoint, StoreError> {
        self.inner.get_checkpoint(source).await
    }
    async fn set_checkpoint(
        &self,
        source: &str,
        cp: &oss_verdict_store::Checkpoint,
    ) -> Result<(), StoreError> {
        self.inner.set_checkpoint(source, cp).await
    }
    async fn thread_summary(
        &self,
        thread: &str,
    ) -> Result<oss_verdict_store::ThreadSummary, StoreError> {
        self.inner.thread_summary(thread).await
    }
    async fn corrections_after_acceptance(
        &self,
        since: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<Vec<oss_verdict_store::TraceCorrection>, StoreError> {
        self.inner.corrections_after_acceptance(since).await
    }
}

/// Far in the future: the clock never bounds the watermark.
const LATER: i64 = i64::MAX;

async fn feed_reads_new_and_late_spans(s: &impl FactStore) {
    let source = Rows::default();
    for span in fixture("thread_happy") {
        source.add(span);
    }
    let overlap = 1_000;
    // Pages of two, so a poll reads several pages.
    let mut feed = TraceFeed::new("test", overlap, 2);
    let first = feed.poll(&source, s, LATER).await.unwrap();
    assert_eq!((first.stats.spans_inserted, first.rejected.len()), (7, 0));
    let cp = s.get_checkpoint("test").await.unwrap();
    assert_eq!(cp.spans_seen, 7);
    let watermark = cp.watermark_unix_nano;

    // Nothing new: nothing is offered to the store again.
    let again = feed.poll(&source, s, LATER).await.unwrap();
    assert_eq!(again, Default::default());

    // A span that arrives late, ending inside the overlap, is read, however
    // long ago it started.
    let mut late = model_call(&fixture("thread_happy"));
    late.span_id = "late-inside".into();
    late.end_unix_nano = watermark - overlap / 2;
    late.start_unix_nano = late.end_unix_nano - 86_400_000_000_000;
    source.add(late.clone());
    assert_eq!(
        feed.poll(&source, s, LATER)
            .await
            .unwrap()
            .stats
            .spans_inserted,
        1
    );

    // A stored span delivered again with a new event: the event is stored.
    let mut with_event = late.clone();
    let mut extra = fixture("thread_happy")
        .into_iter()
        .flat_map(|s| s.events)
        .next()
        .unwrap();
    extra.span_id = with_event.span_id.clone();
    extra
        .attributes
        .insert("supabuild.idempotency_key".into(), "extra-event".into());
    with_event.events.push(extra);
    source.add(with_event.clone());
    assert_eq!(
        feed.poll(&source, s, LATER)
            .await
            .unwrap()
            .stats
            .events_inserted,
        1
    );
    late = with_event;

    // A changed redelivery of a recent span is quarantined, not skipped.
    late.attributes
        .insert("supabuild.step.id".into(), "changed".into());
    source.add(late);
    assert_eq!(
        feed.poll(&source, s, LATER)
            .await
            .unwrap()
            .stats
            .spans_quarantined,
        1
    );

    // One that ended before the overlap is not: the overlap must cover how
    // late spans arrive.
    let mut too_late = model_call(&fixture("thread_happy"));
    too_late.span_id = "late-outside".into();
    too_late.end_unix_nano = watermark - overlap * 5;
    source.add(too_late);
    assert_eq!(
        feed.poll(&source, s, LATER)
            .await
            .unwrap()
            .stats
            .spans_inserted,
        0
    );
    assert_eq!(s.span_count().await.unwrap(), 8);
}

async fn feed_keeps_spans_through_an_outage(s: &impl FactStore) {
    let source = Rows::default();
    let spans = fixture("thread_happy");
    let third = spans[2].span_id.clone();
    for span in spans {
        source.add(span);
    }
    let refusing = Refusing {
        inner: s,
        span_id: Box::leak(third.into_boxed_str()),
        outage_times: 1.into(),
    };
    let mut feed = TraceFeed::new("outage", 1_000, 100);
    assert!(matches!(
        feed.poll(&source, &refusing, LATER).await,
        Err(StoreError::Unavailable(_))
    ));
    // The next poll offers what was not stored, and nothing is lost.
    feed.poll(&source, &refusing, LATER).await.unwrap();
    assert_eq!(s.span_count().await.unwrap(), 7);
}

async fn feed_passes_what_cannot_be_stored(s: &impl FactStore) {
    let source = Rows::default();
    let spans = fixture("thread_happy");
    let second = spans[1].span_id.clone();
    let after = spans[1].end_unix_nano;
    for span in spans {
        source.add(span);
    }
    // A row that cannot be read, between good ones.
    source.push(PageRow {
        position: SpanPosition {
            end_unix_nano: after,
            trace_id: "zz".into(),
            span_id: "".into(),
        },
        span: Err("span without TraceId or SpanId".into()),
    });
    let refusing = Refusing {
        inner: s,
        span_id: Box::leak(second.into_boxed_str()),
        outage_times: (-1000).into(),
    };
    let mut feed = TraceFeed::new("faults", 1_000, 3);
    let r = feed.poll(&source, &refusing, LATER).await.unwrap();
    assert_eq!(
        (r.stats.spans_inserted, r.rejected.len()),
        (6, 2),
        "{:?}",
        r.rejected
    );
    // Reported once: the next poll re-reads both without reporting them again.
    let r = feed.poll(&source, &refusing, LATER).await.unwrap();
    assert_eq!(r, Default::default());
    assert_eq!(s.span_count().await.unwrap(), 6);
}

async fn feed_watermark_never_passes_now(s: &impl FactStore) {
    let source = Rows::default();
    let now = 2_000_000_000_000_000_000;
    let mut ahead = model_call(&fixture("thread_happy"));
    ahead.span_id = "clock-ahead".into();
    ahead.end_unix_nano = now + 86_400_000_000_000;
    source.add(ahead);
    let mut feed = TraceFeed::new("clock", 1_000, 10);
    feed.poll(&source, s, now).await.unwrap();
    assert_eq!(
        s.get_checkpoint("clock").await.unwrap().watermark_unix_nano,
        now
    );
    // A correctly timed span that ends after the last poll is still read.
    let mut on_time = model_call(&fixture("thread_happy"));
    on_time.span_id = "on-time".into();
    on_time.end_unix_nano = now + 5;
    source.add(on_time);
    assert_eq!(
        feed.poll(&source, s, now + 10)
            .await
            .unwrap()
            .stats
            .spans_inserted,
        1
    );
}

async fn retried_call_takes_the_usage_it_reported(s: &impl FactStore) {
    let mut ok = model_call(&fixture("thread_happy"));
    ok.attributes
        .insert("supabuild.thread.id".into(), "thr-retry".into());
    ok.attributes
        .insert("supabuild.idempotency_key".into(), "call-1".into());
    // The first attempt failed and reported no usage; the retry did.
    let mut failed = ok.clone();
    failed.span_id = "attempt-1".into();
    failed.start_unix_nano -= 30_000_000_000;
    failed
        .attributes
        .retain(|k, _| !k.starts_with("gen_ai.usage.") && k != "supabuild.cost.usd");
    ok.span_id = "attempt-2".into();
    ingest(s, &[failed, ok.clone()]).await.unwrap();
    let r = s.thread_summary("thr-retry").await.unwrap();
    assert_eq!(r.model_calls, 1);
    assert_eq!(
        (r.input_tokens, r.cost_usd),
        (
            ok.attributes["gen_ai.usage.input_tokens"].parse().unwrap(),
            Some(ok.attributes["supabuild.cost.usd"].parse().unwrap())
        )
    );
}

async fn nul_characters_are_stored_as_replacements(s: &impl FactStore) {
    let mut span = model_call(&fixture("thread_happy"));
    span.span_id = "with-nul".into();
    span.attributes
        .insert("check.id".into(), "bad\0check".into());
    let stats = ingest(s, &[span.without_nul()]).await.unwrap();
    assert_eq!(stats.spans_inserted, 1);
}

/// A model call on `thread` with these ids and usage.
fn call(
    thread: &str,
    span_id: &str,
    key: Option<&str>,
    model: &str,
    usage: Option<(i64, i64, i64, f64)>,
) -> RawSpan {
    let mut s = model_call(&fixture("thread_happy"));
    s.trace_id = format!("trace-{thread}");
    s.span_id = span_id.into();
    s.span_name = format!("chat {model}");
    s.attributes.retain(|k, _| {
        !k.starts_with("gen_ai.usage.") && k != "supabuild.cost.usd" && !k.ends_with(".model")
    });
    s.attributes
        .insert("supabuild.thread.id".into(), thread.into());
    match key {
        Some(k) => s
            .attributes
            .insert("supabuild.idempotency_key".into(), k.into()),
        None => s.attributes.remove("supabuild.idempotency_key"),
    };
    if let Some((input, output, cached, cost)) = usage {
        s.attributes
            .insert("gen_ai.usage.input_tokens".into(), input.to_string());
        s.attributes
            .insert("gen_ai.usage.output_tokens".into(), output.to_string());
        s.attributes.insert(
            "gen_ai.usage.cache_read.input_tokens".into(),
            cached.to_string(),
        );
        s.attributes
            .insert("supabuild.cost.usd".into(), cost.to_string());
    }
    s.events.clear();
    s
}

async fn thread_summary_adds_each_calls_usage_once(s: &impl FactStore) {
    let mut first = call(
        "usage",
        "zz-first",
        Some("k1"),
        "m",
        Some((100, 10, 1, 0.25)),
    );
    first.start_unix_nano = 1_000;
    // A retry: later, with a smaller span id, and different usage.
    let mut retry = call(
        "usage",
        "aa-retry",
        Some("k1"),
        "m",
        Some((900, 90, 9, 2.0)),
    );
    retry.start_unix_nano = 2_000;
    let keyless_a = call("usage", "keyless-a", None, "m", Some((1, 2, 3, 0.5)));
    let keyless_b = call("usage", "keyless-b", None, "m", Some((10, 20, 30, 1.0)));
    ingest(s, &[first, retry, keyless_a, keyless_b])
        .await
        .unwrap();
    let r = s.thread_summary("usage").await.unwrap();
    assert_eq!(r.model_calls, 3, "one retried call and two without a key");
    assert_eq!(
        (r.input_tokens, r.output_tokens, r.cached_tokens, r.cost_usd),
        (111, 32, 34, Some(1.75)),
        "the retried call's usage is its earliest attempt's"
    );
}

async fn only_post_acceptance_corrections_count(s: &impl FactStore) {
    let mut span = model_call(&fixture("thread_correction_day3"));
    span.span_id = "corrections".into();
    span.attributes
        .insert("supabuild.thread.id".into(), "corr".into());
    let event = |id: &str, post: Option<&str>| {
        let mut e = span.events.first().cloned().unwrap_or_else(|| RawEvent {
            trace_id: span.trace_id.clone(),
            span_id: span.span_id.clone(),
            event_name: String::new(),
            time_unix_nano: 1,
            attributes: Default::default(),
        });
        e.span_id = span.span_id.clone();
        e.event_name = "supabuild.correction".into();
        e.attributes.clear();
        e.attributes
            .insert("supabuild.idempotency_key".into(), id.into());
        if let Some(p) = post {
            e.attributes.insert("post_acceptance".into(), p.into());
        }
        e
    };
    let mut cited = event("c4", Some("true"));
    cited.attributes.insert("cites".into(), "D-9".into());
    cited.time_unix_nano = 7;
    let events = vec![
        event("c1", Some("true")),
        event("c2", Some("false")),
        event("c3", None),
        cited,
    ];
    let orphan = event("c5", Some("true"));
    span.events = events;
    // A correction on a span with no thread is never returned, and does not
    // stop the others from being read.
    let mut threadless = span.clone();
    threadless.span_id = "no-thread".into();
    threadless.attributes.remove("supabuild.thread.id");
    threadless.attributes.remove("gen_ai.conversation.id");
    threadless.events = vec![orphan];
    for e in &mut threadless.events {
        e.span_id = "no-thread".into();
    }
    ingest(s, &[span, threadless]).await.unwrap();
    let r = s.thread_summary("corr").await.unwrap();
    assert_eq!(r.events.get("supabuild.correction"), Some(&4));
    assert_eq!(r.corrections_after_acceptance, 2);
    let all = s.corrections_after_acceptance(None).await.unwrap();
    let mut got: Vec<_> = all
        .iter()
        .map(|c| (c.thread_id.as_str(), c.cites.as_deref(), c.time_unix_nano))
        .collect();
    got.sort();
    let first = span_time(&all, None);
    assert_eq!(got, [("corr", None, first), ("corr", Some("D-9"), 7)]);
    // A pass that starts where this correction was stored still sees it.
    let again = s
        .corrections_after_acceptance(Some(all[0].seen_at))
        .await
        .unwrap();
    assert_eq!(again, all);
}

/// The time of the correction citing `cites`.
fn span_time(all: &[oss_verdict_store::TraceCorrection], cites: Option<&str>) -> i64 {
    all.iter()
        .find(|c| c.cites.as_deref() == cites)
        .map(|c| c.time_unix_nano)
        .unwrap()
}

async fn supabuild_thread_wins_over_conversation(s: &impl FactStore) {
    let mut span = call("named", "both-ids", None, "m", None);
    span.attributes
        .insert("gen_ai.conversation.id".into(), "conversation".into());
    ingest(s, &[span]).await.unwrap();
    assert_eq!(s.thread_summary("named").await.unwrap().spans, 1);
    assert_eq!(s.thread_summary("conversation").await.unwrap().spans, 0);
}

async fn models_sort_by_bytes(s: &impl FactStore) {
    let spans: Vec<RawSpan> = ["gpt4", "gpt-4o", "Claude", "claude-opus"]
        .iter()
        .enumerate()
        .map(|(i, m)| call("models", &format!("m{i}"), None, m, None))
        .collect();
    ingest(s, &spans).await.unwrap();
    assert_eq!(
        s.thread_summary("models").await.unwrap().models,
        ["Claude", "claude-opus", "gpt-4o", "gpt4"]
    );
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
    assert_eq!(c.cost_usd, None, "no call reported a cost");

    // Another operation, named by the conventions, with the model only in
    // the span name.
    let mut gen = model_call(&fixture("thread_happy"));
    gen.attributes
        .retain(|k, _| !k.starts_with("supabuild.") && !k.ends_with(".model"));
    gen.attributes
        .insert("gen_ai.conversation.id".into(), "conv-2".into());
    gen.attributes
        .insert("gen_ai.operation.name".into(), "generate_content".into());
    gen.span_name = "generate_content gemini-x".into();
    gen.span_id = "gen-span".into();
    ingest(s, &[gen]).await.unwrap();
    let c = s.thread_summary("conv-2").await.unwrap();
    assert_eq!(
        (c.model_calls, c.models.clone()),
        (1, vec!["gemini-x".to_owned()])
    );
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
    feed_keeps_spans_through_an_outage,
    feed_passes_what_cannot_be_stored,
    feed_watermark_never_passes_now,
    retried_call_takes_the_usage_it_reported,
    thread_summary_adds_each_calls_usage_once,
    only_post_acceptance_corrections_count,
    supabuild_thread_wins_over_conversation,
    models_sort_by_bytes,
    nul_characters_are_stored_as_replacements,
    plain_genai_spans_group_by_conversation
);
