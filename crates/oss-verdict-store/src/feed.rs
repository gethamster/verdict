//! Following raw spans into the [`FactStore`] as they arrive.
//!
//! Spans are read in the order they ended. Each [`TraceFeed::poll`] reads
//! every span that ended at or after the stored watermark minus the overlap,
//! page by page, and stores it. The overlap covers spans that reach the
//! source late (export delay). Facts are insert-only, so reading a span again
//! is harmless; a row this feed has already handled is not handled again.
//!
//! - The watermark is saved after every page, so a long first read keeps its
//!   progress. A page never moves it past the current time, nor back. One
//!   already ahead of the clock (saved by an earlier version, or before the
//!   clock was set back) is read from the current time, so a span from a
//!   clock that runs ahead cannot hide the spans after it.
//! - A row that cannot be read is reported in [`PollReport::rejected`] and
//!   passed. So is a span, or one of its events, whose data the store
//!   refuses ([`StoreError::refuses_the_data`]): each fact is stored or
//!   passed on its own. Any other error stops the poll, and the next one
//!   starts again from the last saved page.
//! - A page's rows count as handled, and what it passed is reported, only
//!   once its watermark is saved, so a poll that stops part way loses
//!   nothing. A save that does not return (it failed, or the poll was
//!   cancelled during it) is checked by the next poll: if it landed, the
//!   page counts then. What polls did is kept until it is returned: by the
//!   next poll that succeeds, or by [`TraceFeed::take_report`] after one
//!   that failed or was cancelled.

use crate::canon::{EventFact, SpanFact};
use crate::fact::{Checkpoint, FactStore, IngestStats};
use crate::otel::ClickHouseOtelReader;
use crate::otlp::RawSpan;
use crate::StoreError;
use async_trait::async_trait;
use std::collections::HashMap;

/// Where a row sits in the order rows are read in: by when its span ended,
/// then its ids, then a hash of its content. Fields are in that order, so
/// comparing positions compares read order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SpanPosition {
    pub end_unix_nano: i64,
    pub trace_id: String,
    pub span_id: String,
    /// A hash of the row's content, computed by the source. Two versions of
    /// one span that end together get different positions, so a page that
    /// ends between them does not skip the second.
    pub content_hash: u64,
}

impl SpanPosition {
    /// The position of a span held in memory, hashing its content.
    pub fn of(s: &RawSpan) -> Self {
        let mut h = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&hash_with_events(s), &mut h);
        Self {
            end_unix_nano: s.end_unix_nano,
            trace_id: s.trace_id.clone(),
            span_id: s.span_id.clone(),
            content_hash: std::hash::Hasher::finish(&h),
        }
    }
}

/// One row of a page: a span, or why the row could not be read.
#[derive(Debug, Clone)]
pub struct PageRow {
    pub position: SpanPosition,
    pub span: Result<RawSpan, String>,
}

/// Where raw spans are read from: rows that ended at or after `since`, in
/// [`SpanPosition`] order, after `after` when given. A row whose position
/// cannot be read fails the page: a guessed position would page from the
/// wrong place.
#[async_trait]
pub trait SpanSource: Send + Sync {
    async fn page(
        &self,
        since_unix_nano: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<PageRow>, StoreError>;
}

#[async_trait]
impl SpanSource for ClickHouseOtelReader {
    async fn page(
        &self,
        since_unix_nano: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<PageRow>, StoreError> {
        self.raw_spans_page(since_unix_nano, after, limit).await
    }
}

/// What was not stored, and why: a row that cannot be read, a span, or one
/// of a span's events. Each fact of a span is stored or passed on its own:
/// a span's events are offered even when the span itself is refused, since
/// each event carries its thread and stands on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    pub position: SpanPosition,
    /// The event, when it was one of the span's events.
    pub event: Option<RejectedEvent>,
    pub reason: String,
}

/// An event that was not stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedEvent {
    pub name: String,
    /// Its stable id ([`crate::canon::stable_event_id`]).
    pub id: String,
    /// Whether the span the event belongs to was stored.
    pub span_stored: bool,
}

/// What polls did: spans and events stored, and rows passed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PollReport {
    pub stats: IngestStats,
    pub rejected: Vec<Rejected>,
}

/// Why a poll stopped: reading the source failed, or the store did.
#[derive(Debug)]
pub enum PollError {
    /// The trace source (ClickHouse) could not be read.
    Source(StoreError),
    /// The fact store failed, for a reason other than the data it was given.
    Store(StoreError),
}

impl PollError {
    /// Whether this looks like an outage, likely to pass on its own.
    pub fn is_unavailable(&self) -> bool {
        matches!(
            self,
            Self::Source(StoreError::Unavailable(_)) | Self::Store(StoreError::Unavailable(_))
        )
    }
}

impl std::fmt::Display for PollError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source(StoreError::Unavailable(m)) => write!(f, "trace source unavailable: {m}"),
            Self::Source(
                StoreError::Internal(m) | StoreError::Refused(m) | StoreError::Conflict(m),
            ) => write!(f, "trace source: {m}"),
            Self::Source(e) => write!(f, "trace source: {e}"),
            Self::Store(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for PollError {}

/// A row's identity and content: trace id, span id, and the hash of the span
/// and its events, or why the row could not be read.
type RowKey = (String, String, String);

/// Follows one source. Keep it across polls so rows it handled are not
/// handled again.
pub struct TraceFeed {
    source: String,
    overlap_nanos: i64,
    page_size: u32,
    /// Every row handled in a saved page, stored or passed, to when its span
    /// ended, kept while it can be read again. Every version of a span is
    /// kept, so two conflicting rows in the source are not offered again and
    /// again.
    recent: HashMap<RowKey, i64>,
    /// What polls did that no poll has returned yet.
    pending: PollReport,
    /// Saved pages that moved reading forward, since this feed was made.
    advances: u64,
    /// A page whose checkpoint save did not return (it failed, or the poll
    /// was cancelled while it ran). The next poll sees whether it landed.
    unsaved: Option<Unsaved>,
}

/// A page waiting on its checkpoint save: what it handled and passed, and
/// whether it moved reading forward.
struct Unsaved {
    checkpoint: Checkpoint,
    handled: HashMap<RowKey, i64>,
    rejected: Vec<Rejected>,
    read_to: i64,
    advanced: bool,
}

impl TraceFeed {
    /// `source` names the checkpoint; `overlap_nanos` is how far before the
    /// watermark each poll starts reading.
    pub fn new(source: &str, overlap_nanos: i64, page_size: u32) -> Self {
        Self {
            source: source.to_owned(),
            overlap_nanos: overlap_nanos.max(0),
            page_size: page_size.max(1),
            recent: HashMap::new(),
            pending: PollReport::default(),
            advances: 0,
            unsaved: None,
        }
    }

    /// How many saved pages have moved reading forward (past where it had
    /// got): it grows while a long read makes progress, even before the poll
    /// finishes. Re-reading the overlap does not move it.
    pub fn advances(&self) -> u64 {
        self.advances
    }

    /// A page is saved: its rows are not handled again, and what it passed
    /// is reported.
    fn commit(&mut self, page: Unsaved) {
        self.recent.extend(page.handled);
        self.pending.rejected.extend(page.rejected);
        if page.advanced {
            self.advances += 1;
        }
        let keep_from = (page.read_to - self.overlap_nanos).max(0);
        self.recent.retain(|_, end| *end >= keep_from);
    }

    /// Read everything new from `from` into `into`, and return what this
    /// poll did, with anything earlier polls did but did not return.
    /// `now_unix_nano` bounds the watermark. After an error, what the poll
    /// did before it waits for [`Self::take_report`].
    pub async fn poll(
        &mut self,
        from: &dyn SpanSource,
        into: &dyn FactStore,
        now_unix_nano: i64,
    ) -> Result<PollReport, PollError> {
        let mut cp = into
            .get_checkpoint(&self.source)
            .await
            .map_err(PollError::Store)?;
        // A page whose save did not return: if the checkpoint is what it
        // saved, it landed; if not, the page is read again.
        if let Some(page) = self.unsaved.take() {
            if page.checkpoint == cp {
                self.commit(page);
            }
        }
        // How far reading has got. A watermark ahead of the clock would skip
        // every span that ends before it, so reading goes from now instead.
        let mut read_to = cp.watermark_unix_nano.min(now_unix_nano);
        let since = (read_to - self.overlap_nanos).max(0);
        let mut after: Option<SpanPosition> = None;
        loop {
            let rows = from
                .page(since, after.as_ref(), self.page_size)
                .await
                .map_err(PollError::Source)?;
            let Some(last) = rows.last() else { break };
            after = Some(last.position.clone());
            let full = rows.len() as u32 >= self.page_size;
            let mut page = IngestStats::default();
            // What this page handled and passed, kept once the page is saved.
            let mut handled = HashMap::new();
            let mut rejected = Vec::new();
            let mut page_end = read_to;
            for row in rows {
                page_end = page_end.max(row.position.end_unix_nano);
                let key = match &row.span {
                    Ok(s) => (s.trace_id.clone(), s.span_id.clone(), hash_with_events(s)),
                    Err(reason) => (
                        row.position.trace_id.clone(),
                        row.position.span_id.clone(),
                        format!("unreadable:{reason}"),
                    ),
                };
                if self.recent.contains_key(&key) || handled.contains_key(&key) {
                    continue;
                }
                match row.span {
                    Err(reason) => rejected.push(Rejected {
                        position: row.position.clone(),
                        event: None,
                        reason,
                    }),
                    Ok(span) => {
                        let mut stats = IngestStats::default();
                        let stored = store_facts(into, &span, &mut stats).await;
                        add(&mut page, &stats);
                        add(&mut self.pending.stats, &stats);
                        // Not the data's fault: stop, and start again from
                        // the last saved page.
                        for (event, reason) in stored.map_err(PollError::Store)? {
                            rejected.push(Rejected {
                                position: row.position.clone(),
                                event,
                                reason,
                            });
                        }
                    }
                }
                handled.insert(key, row.position.end_unix_nano);
            }
            let before = read_to;
            read_to = page_end.min(now_unix_nano);
            cp.watermark_unix_nano = cp.watermark_unix_nano.max(read_to);
            cp.overlap_nanos = self.overlap_nanos;
            cp.spans_seen += page.spans_inserted;
            cp.events_seen += page.events_inserted;
            cp.conflicts_seen += page.spans_quarantined + page.events_quarantined;
            // Kept until the save returns, so a save that lands while the
            // poll is cancelled still reports what the page passed.
            self.unsaved = Some(Unsaved {
                checkpoint: cp.clone(),
                handled,
                rejected,
                read_to,
                advanced: read_to > before,
            });
            into.set_checkpoint(&self.source, &cp)
                .await
                .map_err(PollError::Store)?;
            if let Some(page) = self.unsaved.take() {
                self.commit(page);
            }
            if !full {
                break;
            }
        }
        Ok(self.take_report())
    }

    /// What polls did that no poll has returned: after a poll failed or was
    /// cancelled (by a timeout, say), the spans and events it stored and the
    /// rows it passed in pages it saved.
    pub fn take_report(&mut self) -> PollReport {
        std::mem::take(&mut self.pending)
    }
}

/// Offer a span and then each of its events to the store, one fact at a
/// time, counting each in `stats`. A fact whose data the store refuses is
/// passed, and the rest are still offered: returns what was passed (the
/// event, or `None` for the span) and why. Any other error stops at once.
async fn store_facts(
    into: &dyn FactStore,
    span: &RawSpan,
    stats: &mut IngestStats,
) -> Result<Vec<(Option<RejectedEvent>, String)>, StoreError> {
    let mut passed = Vec::new();
    let fact = SpanFact::from_raw(span);
    let span_stored = match into.upsert_span(&fact).await {
        Ok(o) => {
            stats.record_span(o);
            true
        }
        Err(e) if e.refuses_the_data() => {
            passed.push((None, e.to_string()));
            false
        }
        Err(e) => return Err(e),
    };
    for e in &span.events {
        let event = EventFact::from_raw(e, fact.thread_id.clone());
        match into.upsert_event(&event).await {
            Ok(o) => stats.record_event(o),
            Err(err) if err.refuses_the_data() => passed.push((
                Some(RejectedEvent {
                    name: e.event_name.clone(),
                    id: event.event_id,
                    span_stored,
                }),
                err.to_string(),
            )),
            Err(err) => return Err(err),
        }
    }
    Ok(passed)
}

/// The span's payload hash with its events', so a redelivery that changes
/// only an event is still offered to the store (and quarantined there).
fn hash_with_events(s: &RawSpan) -> String {
    let span = SpanFact::from_raw(s);
    let mut h = span.payload_hash;
    for e in &s.events {
        h.push(':');
        h.push_str(&EventFact::from_raw(e, span.thread_id.clone()).payload_hash);
    }
    h
}

fn add(total: &mut IngestStats, s: &IngestStats) {
    total.spans_inserted += s.spans_inserted;
    total.spans_duplicate += s.spans_duplicate;
    total.spans_quarantined += s.spans_quarantined;
    total.events_inserted += s.events_inserted;
    total.events_duplicate += s.events_duplicate;
    total.events_quarantined += s.events_quarantined;
}
