//! Following raw spans into the [`FactStore`] as they arrive.
//!
//! Spans are read in the order they ended. Each [`TraceFeed::poll`] reads
//! every span that ended at or after the stored watermark minus an overlap,
//! page by page, and stores it. The overlap covers spans that reach the
//! source late (export delay). Facts are insert-only, so reading a span again
//! is harmless; a span this feed already stored unchanged is not offered to
//! the store again.
//!
//! - A span is remembered as stored only once the store has it, so an outage
//!   part way through loses nothing: the next poll offers it again.
//! - The watermark is saved after every page, so a long first read keeps its
//!   progress, and it never moves past the current time, so one span from a
//!   clock that runs ahead cannot hide the spans after it.
//! - A row that cannot be read, or a span the store refuses as a fault, is
//!   reported in [`PollReport::rejected`] and passed; only an outage stops a
//!   poll.

use crate::canon::{EventFact, SpanFact};
use crate::fact::{ingest, FactStore, IngestStats};
use crate::otel::ClickHouseOtelReader;
use crate::otlp::RawSpan;
use crate::StoreError;
use async_trait::async_trait;
use std::collections::hash_map::Entry;
use std::collections::HashMap;

/// Where a span sits in the order spans are read in: by when it ended, then
/// its ids. Fields are in that order, so comparing positions compares read
/// order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SpanPosition {
    pub end_unix_nano: i64,
    pub trace_id: String,
    pub span_id: String,
}

impl SpanPosition {
    pub fn of(s: &RawSpan) -> Self {
        Self {
            end_unix_nano: s.end_unix_nano,
            trace_id: s.trace_id.clone(),
            span_id: s.span_id.clone(),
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
/// [`SpanPosition`] order, after `after` when given.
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

/// A row or span that was passed rather than stored, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    pub position: SpanPosition,
    pub reason: String,
}

/// What one poll did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PollReport {
    pub stats: IngestStats,
    pub rejected: Vec<Rejected>,
}

/// Follows one source. Keep it across polls so recently stored spans are not
/// offered to the store again.
pub struct TraceFeed {
    source: String,
    overlap_nanos: i64,
    page_size: u32,
    /// What the store has and may be read again: (identity, hash of the
    /// span and its events) to when the span ended. Every version is kept, so
    /// two conflicting rows in the source are not offered again and again.
    recent: HashMap<(String, String, String), i64>,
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
        }
    }

    /// Read everything new from `from` into `into`. `now_unix_nano` bounds
    /// the watermark.
    pub async fn poll(
        &mut self,
        from: &dyn SpanSource,
        into: &dyn FactStore,
        now_unix_nano: i64,
    ) -> Result<PollReport, StoreError> {
        let mut cp = into.get_checkpoint(&self.source).await?;
        let since = (cp.watermark_unix_nano - self.overlap_nanos).max(0);
        let mut report = PollReport::default();
        let mut after: Option<SpanPosition> = None;
        loop {
            let rows = from.page(since, after.as_ref(), self.page_size).await?;
            let Some(last) = rows.last() else { break };
            after = Some(last.position.clone());
            let full = rows.len() as u32 >= self.page_size;
            let mut page = IngestStats::default();
            let mut page_end = cp.watermark_unix_nano;
            for row in rows {
                page_end = page_end.max(row.position.end_unix_nano);
                let span = match row.span {
                    Ok(s) => s,
                    Err(reason) => {
                        // Reported once, not on every poll that re-reads it.
                        let key = (
                            row.position.trace_id.clone(),
                            row.position.span_id.clone(),
                            format!("unreadable:{reason}"),
                        );
                        if let Entry::Vacant(e) = self.recent.entry(key) {
                            e.insert(row.position.end_unix_nano);
                            report.rejected.push(Rejected {
                                position: row.position,
                                reason,
                            });
                        }
                        continue;
                    }
                };
                let key = (
                    span.trace_id.clone(),
                    span.span_id.clone(),
                    hash_with_events(&span),
                );
                if self.recent.contains_key(&key) {
                    continue;
                }
                match ingest(into, std::slice::from_ref(&span)).await {
                    Ok(s) => add(&mut page, &s),
                    // Retried next poll, from the last saved page.
                    Err(e @ StoreError::Unavailable(_)) => return Err(e),
                    // A fault in this span: pass it, and do not offer it again.
                    Err(e) => report.rejected.push(Rejected {
                        position: row.position,
                        reason: e.to_string(),
                    }),
                }
                self.recent.insert(key, span.end_unix_nano);
            }
            add(&mut report.stats, &page);
            cp.watermark_unix_nano = page_end.min(now_unix_nano.max(cp.watermark_unix_nano));
            cp.overlap_nanos = self.overlap_nanos;
            cp.spans_seen += page.spans_inserted;
            cp.events_seen += page.events_inserted;
            cp.conflicts_seen += page.spans_quarantined + page.events_quarantined;
            into.set_checkpoint(&self.source, &cp).await?;
            let keep_from = (cp.watermark_unix_nano - self.overlap_nanos).max(0);
            self.recent.retain(|_, end| *end >= keep_from);
            if !full {
                break;
            }
        }
        Ok(report)
    }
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
