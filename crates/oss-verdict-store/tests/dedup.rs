//! The canonical dedup layer, as one suite run against both fact stores: the
//! in-memory store always, Postgres with `DATABASE_URL` and `--ignored`.
//!
//! A fixture sent twice counts once; a conflicting redelivery is quarantined
//! once, with its payload, and the first-seen fact stays authoritative.

use oss_verdict_store::canon::stable_event_id;
use oss_verdict_store::canon::{EventFact, SpanFact};
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otel::page_rows;
use oss_verdict_store::otlp::{parse_traces, RawEvent, RawSpan};
use oss_verdict_store::pg::MIGRATOR;
use oss_verdict_store::{
    Checkpoint, FactStore, MemFactStore, PageRow, PgFactStore, PollError, PollReport,
    RejectedEvent, SpanPosition, SpanSource, StoreError, TraceFeed, UpsertOutcome,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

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
        .insert("verdict.cost.usd".into(), "9.99".into());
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
    keyless.attributes.remove("verdict.idempotency_key");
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
    assert_eq!(c.events.get("verdict.acceptance"), Some(&1));
    assert_eq!(c.events.get("verdict.correction"), Some(&1));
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

/// Rows in read order, as ClickHouse pages them. Like ClickHouse, it keeps
/// every row it is given: a redelivery is another row.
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

/// Rows as ClickHouse returns them (`JSONEachRow`), turned into a page by
/// the reader's own parsing. ClickHouse filters and sorts on the true
/// position, whatever the reply then says.
#[derive(Default)]
struct JsonRows(std::sync::Mutex<Vec<(SpanPosition, serde_json::Value)>>);

impl JsonRows {
    fn add(&self, s: &RawSpan) {
        let mut v = self.0.lock().unwrap();
        v.push((SpanPosition::of(s), clickhouse_row(s)));
        v.sort_by(|a, b| a.0.cmp(&b.0));
    }
    /// Change the `i`th row of the reply, in read order.
    fn edit(&self, i: usize, f: impl FnOnce(&mut serde_json::Value)) {
        f(&mut self.0.lock().unwrap()[i].1);
    }
}

#[async_trait::async_trait]
impl SpanSource for JsonRows {
    async fn page(
        &self,
        since: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<PageRow>, StoreError> {
        // Give a timeout around the poll a chance to fire.
        tokio::task::yield_now().await;
        let rows: Vec<serde_json::Value> = self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.end_unix_nano >= since)
            .filter(|(p, _)| after.is_none_or(|a| p > a))
            .take(limit as usize)
            .map(|(_, row)| row.clone())
            .collect();
        page_rows(&rows)
    }
}

/// A span as a row of the reader's query.
fn clickhouse_row(s: &RawSpan) -> serde_json::Value {
    serde_json::json!({
        "TraceId": s.trace_id, "SpanId": s.span_id, "ParentSpanId": s.parent_span_id,
        "SpanName": s.span_name, "ServiceName": s.service_name,
        "start_nanos": s.start_unix_nano.to_string(), "end_nanos": s.end_unix_nano.to_string(),
        "ResourceAttributes": {}, "SpanAttributes": s.attributes,
        "ev_ts": s.events.iter().map(|e| e.time_unix_nano.to_string()).collect::<Vec<_>>(),
        "ev_name": s.events.iter().map(|e| e.event_name.clone()).collect::<Vec<_>>(),
        "ev_attrs": s.events.iter().map(|e| e.attributes.clone()).collect::<Vec<_>>(),
        "row_hash": SpanPosition::of(s).content_hash.to_string(),
    })
}

/// How [`Faulty`] fails on a span or event.
#[derive(Clone, Copy)]
enum Fault {
    /// An outage, once.
    Outage,
    /// A store error that is not about the data (no right to write, say),
    /// once.
    NotTheData,
    /// The store refuses the fact's data, every time.
    BadData,
    /// The store never answers, once.
    Hang,
}

impl Fault {
    /// Fail as this fault does; a hang first says so on `hung`.
    async fn fail(self, hung: &tokio::sync::Notify) -> Result<UpsertOutcome, StoreError> {
        match self {
            Fault::Outage => Err(StoreError::Unavailable("connection reset".into())),
            Fault::NotTheData => Err(StoreError::Internal(
                "42501: permission denied for table span_facts".into(),
            )),
            Fault::BadData => Err(StoreError::Refused(
                "22021: invalid byte sequence for encoding \"UTF8\": 0x00".into(),
            )),
            Fault::Hang => {
                hung.notify_one();
                std::future::pending().await
            }
        }
    }
}

/// A store that fails on chosen spans (by span id) and events (by event
/// id), and on saving the checkpoint. When it starts to hang it says so on
/// `hung`, so a test can cancel the poll at exactly that point.
struct Faulty<'a, S> {
    inner: &'a S,
    facts: std::sync::Mutex<Vec<(String, Fault)>>,
    checkpoint_failures: AtomicU32,
    checkpoint_hangs_after_saving: AtomicU32,
    checkpoint_errors_after_saving: AtomicU32,
    hung: tokio::sync::Notify,
}

impl<'a, S> Faulty<'a, S> {
    fn new(inner: &'a S) -> Self {
        Self {
            inner,
            facts: Default::default(),
            checkpoint_failures: 0.into(),
            checkpoint_hangs_after_saving: 0.into(),
            checkpoint_errors_after_saving: 0.into(),
            hung: Default::default(),
        }
    }
    fn fail(self, id: &str, fault: Fault) -> Self {
        self.facts.lock().unwrap().push((id.to_owned(), fault));
        self
    }
    fn fail_checkpoint(self, times: u32) -> Self {
        self.checkpoint_failures.store(times, Ordering::SeqCst);
        self
    }
    /// Save the checkpoint, then never answer, `times` times.
    fn hang_after_saving_checkpoint(self, times: u32) -> Self {
        self.checkpoint_hangs_after_saving
            .store(times, Ordering::SeqCst);
        self
    }
    /// Save the checkpoint, then answer with an outage (the answer is lost
    /// after the commit), `times` times.
    fn error_after_saving_checkpoint(self, times: u32) -> Self {
        self.checkpoint_errors_after_saving
            .store(times, Ordering::SeqCst);
        self
    }
    /// The fault for this fact, if any; one that happens once is used up.
    fn fault(&self, id: &str) -> Option<Fault> {
        let mut v = self.facts.lock().unwrap();
        let i = v.iter().position(|(f, _)| f == id)?;
        let fault = v[i].1;
        if !matches!(fault, Fault::BadData) {
            v.remove(i);
        }
        Some(fault)
    }
}

#[async_trait::async_trait]
impl<S: FactStore> FactStore for Faulty<'_, S> {
    async fn upsert_span(&self, f: &SpanFact) -> Result<UpsertOutcome, StoreError> {
        match self.fault(&f.span_id) {
            None => self.inner.upsert_span(f).await,
            Some(fault) => fault.fail(&self.hung).await,
        }
    }
    async fn upsert_event(&self, f: &EventFact) -> Result<UpsertOutcome, StoreError> {
        match self.fault(&f.event_id) {
            None => self.inner.upsert_event(f).await,
            Some(fault) => fault.fail(&self.hung).await,
        }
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
    async fn get_checkpoint(&self, source: &str) -> Result<Checkpoint, StoreError> {
        self.inner.get_checkpoint(source).await
    }
    async fn set_checkpoint(&self, source: &str, cp: &Checkpoint) -> Result<(), StoreError> {
        let once = |n: &AtomicU32| {
            n.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
        };
        if once(&self.checkpoint_failures) {
            return Err(StoreError::Unavailable("connection reset".into()));
        }
        let saved = self.inner.set_checkpoint(source, cp).await;
        if once(&self.checkpoint_hangs_after_saving) {
            self.hung.notify_one();
            return std::future::pending().await;
        }
        if saved.is_ok() && once(&self.checkpoint_errors_after_saving) {
            return Err(StoreError::Unavailable(
                "connection reset after commit".into(),
            ));
        }
        saved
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

/// A fixture's spans in read order, under a trace id of their own (events
/// too), so one store can take several copies.
fn in_read_order(name: &str, tag: &str) -> Vec<RawSpan> {
    let mut spans = fixture(name);
    for s in &mut spans {
        s.trace_id = format!("{tag}-{}", s.trace_id);
        for e in &mut s.events {
            e.trace_id = s.trace_id.clone();
        }
    }
    spans.sort_by_key(SpanPosition::of);
    spans
}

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
        .insert("verdict.idempotency_key".into(), "extra-event".into());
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
        .insert("verdict.step.id".into(), "changed".into());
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

/// A model call with three events, keyed `{tag}-1` to `{tag}-3`.
fn with_three_events(tag: &str) -> RawSpan {
    let mut span = model_call(&fixture("thread_happy"));
    span.span_id = format!("{tag}-span");
    span.events = (1..=3)
        .map(|i| RawEvent {
            trace_id: span.trace_id.clone(),
            span_id: span.span_id.clone(),
            event_name: format!("verdict.event-{i}"),
            time_unix_nano: span.end_unix_nano,
            attributes: [("verdict.idempotency_key".to_owned(), format!("{tag}-{i}"))].into(),
        })
        .collect();
    span
}

async fn feed_stores_or_passes_each_fact_on_its_own(s: &impl FactStore) {
    // The store refuses the second event's data: the span and the other
    // events are stored, and only that event is reported.
    let span = with_three_events("refused");
    let second = &span.events[1];
    let source = Rows::default();
    source.add(span.clone());
    let store = Faulty::new(s).fail(&stable_event_id(second), Fault::BadData);
    let mut feed = TraceFeed::new("per-fact", 1_000, 100);
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert_eq!((r.stats.spans_inserted, r.stats.events_inserted), (1, 2));
    let passed: Vec<_> = r.rejected.iter().map(|x| x.event.clone()).collect();
    assert_eq!(
        passed,
        [Some(RejectedEvent {
            name: second.event_name.clone(),
            id: stable_event_id(second),
            span_stored: true,
        })]
    );

    // The store refuses the span itself: its events are stored all the same,
    // since each carries its thread and stands on its own. An event refused
    // too is reported as one whose span was not stored.
    let span = with_three_events("span-refused");
    let third = &span.events[2];
    let source = Rows::default();
    source.add(span.clone());
    let store = Faulty::new(s)
        .fail(&span.span_id, Fault::BadData)
        .fail(&stable_event_id(third), Fault::BadData);
    let mut feed = TraceFeed::new("per-fact-span", 1_000, 100);
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert_eq!((r.stats.spans_inserted, r.stats.events_inserted), (0, 2));
    let passed: Vec<_> = r.rejected.iter().map(|x| x.event.clone()).collect();
    assert_eq!(
        passed,
        [
            None,
            Some(RejectedEvent {
                name: third.event_name.clone(),
                id: stable_event_id(third),
                span_stored: false,
            })
        ]
    );

    // An outage at the second event stops the poll; what was stored before
    // it is counted, and the next poll stores the rest.
    let span = with_three_events("outage");
    let source = Rows::default();
    source.add(span.clone());
    let store = Faulty::new(s).fail(&stable_event_id(&span.events[1]), Fault::Outage);
    let mut feed = TraceFeed::new("per-fact-outage", 1_000, 100);
    assert!(feed.poll(&source, &store, LATER).await.is_err());
    let r = feed.take_report();
    assert_eq!((r.stats.spans_inserted, r.stats.events_inserted), (1, 1));
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert_eq!((r.stats.events_inserted, r.rejected.len()), (2, 0));
}

async fn feed_stops_on_a_store_error_not_about_the_data(s: &impl FactStore) {
    let source = Rows::default();
    let spans = fixture("thread_happy");
    let third = spans[2].span_id.clone();
    for span in spans {
        source.add(span);
    }
    let store = Faulty::new(s).fail(&third, Fault::NotTheData);
    let mut feed = TraceFeed::new("not-the-data", 1_000, 100);
    let polled = feed.poll(&source, &store, LATER).await;
    assert!(
        matches!(polled, Err(PollError::Store(StoreError::Internal(_)))),
        "{polled:?}"
    );
    assert!(feed.take_report().rejected.is_empty(), "nothing is passed");
    // The next poll stores the span.
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert!(r.rejected.is_empty(), "{:?}", r.rejected);
    assert_eq!(s.span_count().await.unwrap(), 7);
}

async fn feed_reports_what_it_passed_when_a_poll_fails(s: &impl FactStore) {
    // Pages of two; the first span's data is refused.
    let run = |tag: &str| {
        let spans = in_read_order("thread_happy", tag);
        let source = Rows::default();
        for span in spans.clone() {
            source.add(span);
        }
        (spans, source, TraceFeed::new(tag, 1_000, 2))
    };

    // The store fails after the first page is saved: what that page passed
    // is reported, and not again.
    let (spans, source, mut feed) = run("fails-later");
    let store = Faulty::new(s)
        .fail(&spans[0].span_id, Fault::BadData)
        .fail(&spans[2].span_id, Fault::Outage);
    assert!(feed.poll(&source, &store, LATER).await.is_err());
    let r = feed.take_report();
    assert_eq!((r.rejected.len(), r.stats.spans_inserted), (1, 1));
    assert_eq!(r.rejected[0].position.span_id, spans[0].span_id);
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert_eq!((r.rejected.len(), r.stats.spans_inserted), (0, 5));

    // Saving the first page fails: it is read again, and what it passed is
    // reported then, once.
    let (spans, source, mut feed) = run("save-fails");
    let store = Faulty::new(s)
        .fail(&spans[0].span_id, Fault::BadData)
        .fail_checkpoint(1);
    assert!(feed.poll(&source, &store, LATER).await.is_err());
    let failed = feed.take_report();
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert_eq!(
        (passed(&failed), passed(&r)),
        (vec![], vec![spans[0].span_id.clone()])
    );
    assert_eq!(failed.stats.spans_inserted + r.stats.spans_inserted, 6);

    // The poll is cancelled, as by a timeout, while the store hangs.
    let (spans, source, mut feed) = run("cancelled");
    let store = Faulty::new(s)
        .fail(&spans[0].span_id, Fault::BadData)
        .fail(&spans[2].span_id, Fault::Hang);
    cancel_when_it_hangs(&mut feed, &source, &store).await;
    let r = feed.take_report();
    assert_eq!((r.rejected.len(), r.stats.spans_inserted), (1, 1));
    let r = poll_in_time(&mut feed, &source, &store).await;
    assert_eq!((r.rejected.len(), r.stats.spans_inserted), (0, 5));
    assert_eq!(s.span_count().await.unwrap(), 18);
}

/// What a failed poll did, if no one takes it, comes back with the next poll
/// that succeeds.
async fn a_failed_polls_work_comes_back_with_the_next_poll(s: &impl FactStore) {
    let spans = in_read_order("thread_happy", "carried");
    let source = Rows::default();
    for span in spans.clone() {
        source.add(span);
    }
    let store = Faulty::new(s)
        .fail(&spans[0].span_id, Fault::BadData)
        .fail(&spans[2].span_id, Fault::Outage);
    let mut feed = TraceFeed::new("carried", 1_000, 2);
    assert!(feed.poll(&source, &store, LATER).await.is_err());
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert_eq!((r.rejected.len(), r.stats.spans_inserted), (1, 6));
}

/// A row delivered twice into one page is handled once: stored once, and
/// reported once if it cannot be stored.
async fn a_row_twice_in_one_page_is_handled_once(s: &impl FactStore) {
    let source = Rows::default();
    let unreadable = PageRow {
        position: SpanPosition {
            end_unix_nano: 5,
            trace_id: "t".into(),
            span_id: "s".into(),
            content_hash: 0,
        },
        span: Err("span without TraceId or SpanId".into()),
    };
    source.push(unreadable.clone());
    source.push(unreadable);
    let span = in_read_order("thread_happy", "twice")[0].clone();
    source.add(span.clone());
    source.add(span);
    let mut feed = TraceFeed::new("twice", 1_000, 100);
    let r = feed.poll(&source, s, LATER).await.unwrap();
    assert_eq!(r.rejected.len(), 1, "{:?}", r.rejected);
    assert_eq!((r.stats.spans_inserted, r.stats.spans_duplicate), (1, 0));
}

/// A poll cancelled while saving its checkpoint, after the save landed:
/// what the page passed is reported by the next poll, once, though its rows
/// are now behind the overlap and are not read again.
async fn a_save_that_lands_as_the_poll_is_cancelled_still_reports(s: &impl FactStore) {
    let spans = in_read_order("thread_happy", "landed");
    let source = Rows::default();
    for span in spans.clone() {
        source.add(span);
    }
    let store = Faulty::new(s)
        .fail(&spans[0].span_id, Fault::BadData)
        .hang_after_saving_checkpoint(1);
    // One page of everything; the overlap covers only the last span.
    let mut feed = TraceFeed::new("landed", 1_000, 100);
    cancel_when_it_hangs(&mut feed, &source, &store).await;
    let landed = s.get_checkpoint("landed").await.unwrap();
    assert_eq!(landed.watermark_unix_nano, spans[6].end_unix_nano);
    let cancelled = feed.take_report();
    let r = poll_in_time(&mut feed, &source, &store).await;
    assert_eq!(
        (passed(&cancelled), passed(&r)),
        (vec![], vec![spans[0].span_id.clone()])
    );
    assert_eq!(s.span_count().await.unwrap(), 6);
}

/// A save that lands but answers with an error (the answer is lost after
/// the commit): what the page passed is reported by the next poll, once.
async fn a_save_that_lands_but_answers_with_an_error_still_reports(s: &impl FactStore) {
    let spans = in_read_order("thread_happy", "landed-error");
    let source = Rows::default();
    for span in spans.clone() {
        source.add(span);
    }
    let store = Faulty::new(s)
        .fail(&spans[0].span_id, Fault::BadData)
        .error_after_saving_checkpoint(1);
    let mut feed = TraceFeed::new("landed-error", 1_000, 100);
    assert!(feed.poll(&source, &store, LATER).await.is_err());
    let failed = feed.take_report();
    let r = poll_in_time(&mut feed, &source, &store).await;
    assert_eq!(
        (passed(&failed), passed(&r)),
        (vec![], vec![spans[0].span_id.clone()])
    );
}

/// The store itself keeps a watermark from moving back, whoever writes it;
/// the rest of the checkpoint is replaced.
async fn a_stored_watermark_never_moves_back(s: &impl FactStore) {
    let at = |watermark_unix_nano, spans_seen| Checkpoint {
        watermark_unix_nano,
        spans_seen,
        ..Default::default()
    };
    s.set_checkpoint("back", &at(10, 1)).await.unwrap();
    s.set_checkpoint("back", &at(5, 2)).await.unwrap();
    assert_eq!(s.get_checkpoint("back").await.unwrap(), at(10, 2));
}

/// The span ids a report passed.
fn passed(r: &PollReport) -> Vec<String> {
    r.rejected
        .iter()
        .map(|x| x.position.span_id.clone())
        .collect()
}

/// Poll until `store` starts to hang, and cancel the poll there, as a
/// timeout would.
async fn cancel_when_it_hangs<S: FactStore>(
    feed: &mut TraceFeed,
    from: &dyn SpanSource,
    store: &Faulty<'_, S>,
) {
    tokio::select! {
        r = feed.poll(from, store, LATER) => panic!("the poll ended instead of hanging: {r:?}"),
        _ = store.hung.notified() => {}
    }
}

/// A poll that must neither hang nor fail.
async fn poll_in_time(
    feed: &mut TraceFeed,
    from: &dyn SpanSource,
    into: &dyn FactStore,
) -> PollReport {
    tokio::time::timeout(Duration::from_secs(60), feed.poll(from, into, LATER))
        .await
        .expect("the poll does not hang")
        .unwrap()
}

async fn feed_saves_its_place_after_every_page(s: &impl FactStore) {
    let spans = in_read_order("thread_happy", "pages");
    let source = Rows::default();
    for span in spans.clone() {
        source.add(span);
    }
    // Pages of two: the fifth span is on the third page.
    let store = Faulty::new(s).fail(&spans[4].span_id, Fault::Outage);
    let mut feed = TraceFeed::new("pages", 1_000, 2);
    assert!(matches!(
        feed.poll(&source, &store, LATER).await,
        Err(PollError::Store(StoreError::Unavailable(_)))
    ));
    let cp = s.get_checkpoint("pages").await.unwrap();
    assert_eq!(
        (cp.watermark_unix_nano, cp.spans_seen),
        (spans[3].end_unix_nano, 4)
    );
    // A restart: a new feed, remembering nothing, carries on from there.
    let mut restarted = TraceFeed::new("pages", 1_000, 2);
    restarted.poll(&source, s, LATER).await.unwrap();
    assert_eq!(s.span_count().await.unwrap(), 7);
}

async fn feed_reads_both_versions_of_a_span_across_a_page_boundary(s: &impl FactStore) {
    let spans = in_read_order("thread_happy", "boundary");
    let source = Rows::default();
    for span in spans.clone() {
        source.add(span);
    }
    // A conflicting redelivery: the same span, ending at the same time.
    let mut changed = spans[1].clone();
    changed
        .attributes
        .insert("verdict.step.id".into(), "changed".into());
    source.add(changed);
    // Pages of two end between the two versions, whichever sorts first.
    let mut feed = TraceFeed::new("boundary", 1_000, 2);
    let r = feed.poll(&source, s, LATER).await.unwrap();
    assert_eq!((r.stats.spans_inserted, r.stats.spans_quarantined), (7, 1));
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
            content_hash: 0,
        },
        span: Err("span without TraceId or SpanId".into()),
    });
    let store = Faulty::new(s).fail(&second, Fault::BadData);
    let mut feed = TraceFeed::new("faults", 1_000, 3);
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert_eq!(
        (r.stats.spans_inserted, r.rejected.len()),
        (6, 2),
        "{:?}",
        r.rejected
    );
    // Reported once: the next poll re-reads both without reporting them again.
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert_eq!(r, Default::default());
    assert_eq!(s.span_count().await.unwrap(), 6);
}

async fn feed_stops_at_a_row_whose_end_time_cannot_be_read(s: &impl FactStore) {
    let source = JsonRows::default();
    for span in &fixture("thread_happy") {
        source.add(span);
    }
    // The second row in read order comes back with an end time that is not
    // a number. Pages of two end on it.
    let mut original = serde_json::Value::Null;
    source.edit(1, |row| {
        original = row["end_nanos"].clone();
        row["end_nanos"] = "2026-11-05 12:00:00.000000000".into();
    });
    let mut feed = TraceFeed::new("end-times", 1_000, 2);
    let polled = tokio::time::timeout(Duration::from_secs(5), feed.poll(&source, s, LATER))
        .await
        .expect("the poll ends rather than paging from the start again");
    assert!(matches!(polled, Err(PollError::Source(_))), "{polled:?}");
    assert!(feed.take_report().rejected.is_empty(), "nothing is passed");
    assert_eq!(
        s.get_checkpoint("end-times")
            .await
            .unwrap()
            .watermark_unix_nano,
        0
    );
    // Once the row reads, every span is stored.
    source.edit(1, |row| row["end_nanos"] = original);
    let r = feed.poll(&source, s, LATER).await.unwrap();
    assert_eq!((r.stats.spans_inserted, r.rejected.len()), (7, 0));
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

async fn feed_reads_from_now_when_the_watermark_is_ahead(s: &impl FactStore) {
    let now = 2_000_000_000_000_000_000;
    // Saved ahead of the clock, as a feed that did not bound it could.
    let ahead = Checkpoint {
        watermark_unix_nano: now + 86_400_000_000_000,
        ..Default::default()
    };
    s.set_checkpoint("ahead", &ahead).await.unwrap();
    let source = Rows::default();
    let mut span = model_call(&fixture("thread_happy"));
    span.span_id = "just-ended".into();
    span.end_unix_nano = now - 1_000;
    source.add(span);
    let mut feed = TraceFeed::new("ahead", 10_000, 10);
    let r = feed.poll(&source, s, now).await.unwrap();
    assert_eq!(r.stats.spans_inserted, 1);
    assert_eq!(
        feed.poll(&source, s, now).await.unwrap(),
        Default::default()
    );
}

async fn feed_watermark_only_moves_forward(s: &impl FactStore) {
    let source = Rows::default();
    let spans = in_read_order("thread_happy", "forward");
    let last_end = spans.last().unwrap().end_unix_nano;
    for span in spans {
        source.add(span);
    }
    // A row that cannot be read ends last: the watermark passes it too.
    source.push(PageRow {
        position: SpanPosition {
            end_unix_nano: last_end + 1_000,
            trace_id: "unreadable".into(),
            span_id: "row".into(),
            content_hash: 0,
        },
        span: Err("span without TraceId or SpanId".into()),
    });
    let mut feed = TraceFeed::new("forward", 1_000_000, 3);
    feed.poll(&source, s, LATER).await.unwrap();
    let cp = s.get_checkpoint("forward").await.unwrap();
    assert_eq!(cp.watermark_unix_nano, last_end + 1_000);
    // A clock behind the watermark (set back, or another host's) does not
    // move it back.
    feed.poll(&source, s, last_end - 10_000).await.unwrap();
    let cp = s.get_checkpoint("forward").await.unwrap();
    assert_eq!(cp.watermark_unix_nano, last_end + 1_000);
}

async fn retried_call_takes_the_usage_it_reported(s: &impl FactStore) {
    let mut ok = model_call(&fixture("thread_happy"));
    ok.attributes
        .insert("verdict.thread.id".into(), "thr-retry".into());
    ok.attributes
        .insert("verdict.idempotency_key".into(), "call-1".into());
    // The first attempt failed and reported no usage; the retry did.
    let mut failed = ok.clone();
    failed.span_id = "attempt-1".into();
    failed.start_unix_nano -= 30_000_000_000;
    failed
        .attributes
        .retain(|k, _| !k.starts_with("gen_ai.usage.") && k != "verdict.cost.usd");
    ok.span_id = "attempt-2".into();
    ingest(s, &[failed, ok.clone()]).await.unwrap();
    let r = s.thread_summary("thr-retry").await.unwrap();
    assert_eq!(r.model_calls, 1);
    assert_eq!(
        (r.input_tokens, r.cost_usd),
        (
            ok.attributes["gen_ai.usage.input_tokens"].parse().unwrap(),
            Some(ok.attributes["verdict.cost.usd"].parse().unwrap())
        )
    );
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
        !k.starts_with("gen_ai.usage.") && k != "verdict.cost.usd" && !k.ends_with(".model")
    });
    s.attributes
        .insert("verdict.thread.id".into(), thread.into());
    match key {
        Some(k) => s
            .attributes
            .insert("verdict.idempotency_key".into(), k.into()),
        None => s.attributes.remove("verdict.idempotency_key"),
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
            .insert("verdict.cost.usd".into(), cost.to_string());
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
        .insert("verdict.thread.id".into(), "corr".into());
    let event = |id: &str, post: Option<&str>| {
        let mut e = span.events.first().cloned().unwrap_or_else(|| RawEvent {
            trace_id: span.trace_id.clone(),
            span_id: span.span_id.clone(),
            event_name: String::new(),
            time_unix_nano: 1,
            attributes: Default::default(),
        });
        e.span_id = span.span_id.clone();
        e.event_name = "verdict.correction".into();
        e.attributes.clear();
        e.attributes
            .insert("verdict.idempotency_key".into(), id.into());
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
    threadless.attributes.remove("verdict.thread.id");
    threadless.attributes.remove("gen_ai.conversation.id");
    threadless.events = vec![orphan];
    for e in &mut threadless.events {
        e.span_id = "no-thread".into();
    }
    ingest(s, &[span, threadless]).await.unwrap();
    let r = s.thread_summary("corr").await.unwrap();
    assert_eq!(r.events.get("verdict.correction"), Some(&4));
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
    // Corrections stored before `since` are not read again.
    let newest = all.iter().map(|c| c.seen_at).max().unwrap();
    assert_eq!(
        s.corrections_after_acceptance(Some(newest + chrono::Duration::microseconds(1)))
            .await
            .unwrap(),
        []
    );
}

/// The time of the correction citing `cites`.
fn span_time(all: &[oss_verdict_store::TraceCorrection], cites: Option<&str>) -> i64 {
    all.iter()
        .find(|c| c.cites.as_deref() == cites)
        .map(|c| c.time_unix_nano)
        .unwrap()
}

async fn verdict_thread_wins_over_conversation(s: &impl FactStore) {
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

async fn operation_name_decides_a_model_call(s: &impl FactStore) {
    // A `chat` span name counts only when the operation name does not say
    // otherwise.
    let spans: Vec<RawSpan> = ["execute_tool", "embeddings", "text_completion"]
        .iter()
        .enumerate()
        .map(|(i, op)| {
            let mut c = call("ops", &format!("op{i}"), None, "x", None);
            c.span_name = "chat x".into();
            c.attributes
                .insert("gen_ai.operation.name".into(), (*op).into());
            c
        })
        .collect();
    ingest(s, &spans).await.unwrap();
    assert_eq!(s.thread_summary("ops").await.unwrap().model_calls, 1);
}

async fn plain_genai_spans_group_by_conversation(s: &impl FactStore) {
    // A model call from any GenAI instrumentation: no `verdict.*` attributes,
    // only the OTel conversation id.
    let mut call = model_call(&fixture("thread_happy"));
    call.attributes.retain(|k, _| !k.starts_with("verdict."));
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
        .retain(|k, _| !k.starts_with("verdict.") && !k.ends_with(".model"));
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
    feed_stores_or_passes_each_fact_on_its_own,
    feed_stops_on_a_store_error_not_about_the_data,
    feed_reports_what_it_passed_when_a_poll_fails,
    a_failed_polls_work_comes_back_with_the_next_poll,
    a_row_twice_in_one_page_is_handled_once,
    a_save_that_lands_as_the_poll_is_cancelled_still_reports,
    a_save_that_lands_but_answers_with_an_error_still_reports,
    a_stored_watermark_never_moves_back,
    feed_saves_its_place_after_every_page,
    feed_reads_both_versions_of_a_span_across_a_page_boundary,
    feed_passes_what_cannot_be_stored,
    feed_stops_at_a_row_whose_end_time_cannot_be_read,
    feed_watermark_never_passes_now,
    feed_reads_from_now_when_the_watermark_is_ahead,
    feed_watermark_only_moves_forward,
    retried_call_takes_the_usage_it_reported,
    thread_summary_adds_each_calls_usage_once,
    only_post_acceptance_corrections_count,
    verdict_thread_wins_over_conversation,
    models_sort_by_bytes,
    operation_name_decides_a_model_call,
    plain_genai_spans_group_by_conversation
);

/// On Postgres itself: a span whose data it cannot hold is passed and
/// reported, while a server that is read-only (as during a failover) stops
/// the poll, and the spans are stored once it is writable again.
#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres_refusing_data_differs_from_postgres_failing(
    pool_opts: sqlx::postgres::PgPoolOptions,
    connect_opts: sqlx::postgres::PgConnectOptions,
) {
    let writable = PgFactStore::from_pool(
        pool_opts
            .clone()
            .connect_with(connect_opts.clone())
            .await
            .unwrap(),
    );
    let read_only = PgFactStore::from_pool(
        pool_opts
            .connect_with(connect_opts.options([("default_transaction_read_only", "on")]))
            .await
            .unwrap(),
    );
    let source = Rows::default();
    let spans = fixture("thread_happy");
    // NUL, which Postgres cannot store in text; only the readers replace it.
    let mut nul = model_call(&spans);
    nul.span_id = "with-nul".into();
    nul.attributes
        .insert("check.id".into(), "bad\0check".into());
    for span in spans.into_iter().chain([nul]) {
        source.add(span);
    }
    let mut feed = TraceFeed::new("postgres", 1_000, 100);
    let polled = feed.poll(&source, &read_only, LATER).await;
    assert!(
        matches!(polled, Err(PollError::Store(StoreError::Unavailable(_)))),
        "{polled:?}"
    );
    assert!(feed.take_report().rejected.is_empty(), "nothing is passed");

    let r = feed.poll(&source, &writable, LATER).await.unwrap();
    assert_eq!(r.rejected.len(), 1, "{:?}", r.rejected);
    assert_eq!(r.rejected[0].position.span_id, "with-nul");
    assert_eq!(writable.span_count().await.unwrap(), 7);
}

/// On Postgres: a span with a value too large to index (SQLSTATE 54000) is
/// passed and reported like any data Postgres cannot hold, and reading goes on.
#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres_passes_a_span_too_large_to_index(pool: sqlx::PgPool) {
    let store = PgFactStore::from_pool(pool);
    let source = Rows::default();
    let spans = fixture("thread_happy");
    let mut huge = model_call(&spans);
    huge.span_id = "huge-thread".into();
    // Incompressible hex, so the index entry stays over Postgres's limit.
    let thread: String = (0u64..1000)
        .flat_map(|i| {
            let x = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            (0..16)
                .rev()
                .map(move |d| char::from_digit(((x >> (d * 4)) & 0xf) as u32, 16).unwrap_or('0'))
        })
        .collect();
    huge.attributes.insert("verdict.thread.id".into(), thread);
    for span in spans.into_iter().chain([huge]) {
        source.add(span);
    }
    let mut feed = TraceFeed::new("too-large", 1_000, 100);
    let r = feed.poll(&source, &store, LATER).await.unwrap();
    assert_eq!(r.rejected.len(), 1, "{:?}", r.rejected);
    assert_eq!(r.rejected[0].position.span_id, "huge-thread");
    assert!(
        r.rejected[0].reason.contains("54000"),
        "{}",
        r.rejected[0].reason
    );
    assert_eq!(store.span_count().await.unwrap(), 7);
}

/// On Postgres: a missing checkpoint table is a fault to fix, not an outage
/// to wait out.
#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres_without_its_checkpoint_table_is_not_an_outage(pool: sqlx::PgPool) {
    sqlx::query("DROP TABLE oss_verdict.ingest_checkpoints")
        .execute(&pool)
        .await
        .unwrap();
    let store = PgFactStore::from_pool(pool);
    let source = Rows::default();
    let mut feed = TraceFeed::new("no-table", 1_000, 100);
    let polled = feed.poll(&source, &store, LATER).await;
    assert!(
        matches!(polled, Err(PollError::Store(StoreError::Internal(_)))),
        "{polled:?}"
    );
}

/// On Postgres: a stored span whose payload hash cannot be read back (here,
/// no privilege to read it) is a fault to fix, not an outage to wait out.
#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres_unable_to_read_a_stored_span_back_is_not_an_outage(
    pool_opts: sqlx::postgres::PgPoolOptions,
    connect_opts: sqlx::postgres::PgConnectOptions,
) {
    let owner = pool_opts
        .clone()
        .connect_with(connect_opts.clone())
        .await
        .unwrap();
    let span = SpanFact::from_raw(&model_call(&fixture("thread_happy")));
    PgFactStore::from_pool(owner.clone())
        .upsert_span(&span)
        .await
        .unwrap();
    // May add spans and find them by identity, but not read their hashes.
    let role = format!("feed_test_{}_{}", std::process::id(), line!());
    for sql in [
        format!("CREATE ROLE {role} LOGIN PASSWORD 'feed-test'"),
        format!("GRANT USAGE ON SCHEMA oss_verdict TO {role}"),
        format!("GRANT INSERT, SELECT (trace_id, span_id) ON oss_verdict.span_facts TO {role}"),
    ] {
        sqlx::query(&sql).execute(&owner).await.unwrap();
    }
    let limited = pool_opts
        .connect_with(connect_opts.username(&role).password("feed-test"))
        .await
        .unwrap();
    let again = PgFactStore::from_pool(limited.clone())
        .upsert_span(&span)
        .await;
    limited.close().await;
    for sql in [format!("DROP OWNED BY {role}"), format!("DROP ROLE {role}")] {
        sqlx::query(&sql).execute(&owner).await.unwrap();
    }
    assert!(matches!(again, Err(StoreError::Internal(_))), "{again:?}");
}

/// On Postgres: the same for a stored event whose payload hash cannot be
/// read back.
#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres_unable_to_read_a_stored_event_back_is_not_an_outage(
    pool_opts: sqlx::postgres::PgPoolOptions,
    connect_opts: sqlx::postgres::PgConnectOptions,
) {
    let owner = pool_opts
        .clone()
        .connect_with(connect_opts.clone())
        .await
        .unwrap();
    let span = with_three_events("event-privilege");
    let event = EventFact::from_raw(&span.events[0], None);
    PgFactStore::from_pool(owner.clone())
        .upsert_event(&event)
        .await
        .unwrap();
    // May add events and find them by id, but not read their hashes.
    let role = format!("feed_test_{}_{}", std::process::id(), line!());
    for sql in [
        format!("CREATE ROLE {role} LOGIN PASSWORD 'feed-test'"),
        format!("GRANT USAGE ON SCHEMA oss_verdict TO {role}"),
        format!("GRANT INSERT, SELECT (event_id) ON oss_verdict.event_facts TO {role}"),
    ] {
        sqlx::query(&sql).execute(&owner).await.unwrap();
    }
    let limited = pool_opts
        .connect_with(connect_opts.username(&role).password("feed-test"))
        .await
        .unwrap();
    let again = PgFactStore::from_pool(limited.clone())
        .upsert_event(&event)
        .await;
    limited.close().await;
    for sql in [format!("DROP OWNED BY {role}"), format!("DROP ROLE {role}")] {
        sqlx::query(&sql).execute(&owner).await.unwrap();
    }
    assert!(matches!(again, Err(StoreError::Internal(_))), "{again:?}");
}
