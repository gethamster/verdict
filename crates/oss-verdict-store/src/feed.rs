//! Following raw spans into the [`FactStore`] as they arrive.
//!
//! Each [`TraceFeed::poll`] reads every span that started at or after the
//! stored watermark minus an overlap, page by page, and ingests it. The
//! overlap catches spans that arrive late (a long span is exported when it
//! ends, with its start time). Facts are insert-only, so reading a span again
//! is harmless; spans this feed already stored unchanged are skipped without
//! touching the store.

use crate::canon::SpanFact;
use crate::fact::{ingest, FactStore, IngestStats};
use crate::otel::{ClickHouseOtelReader, SpanPosition};
use crate::otlp::RawSpan;
use crate::StoreError;
use async_trait::async_trait;
use std::collections::HashMap;

/// Where raw spans are read from, in `(start, trace id, span id)` order.
#[async_trait]
pub trait SpanSource: Send + Sync {
    async fn page(
        &self,
        since_unix_nano: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<RawSpan>, StoreError>;
}

#[async_trait]
impl SpanSource for ClickHouseOtelReader {
    async fn page(
        &self,
        since_unix_nano: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<RawSpan>, StoreError> {
        self.raw_spans_page(since_unix_nano, after, limit).await
    }
}

/// Follows one source. Keep it across polls so recently stored spans are not
/// offered to the store again.
pub struct TraceFeed {
    source: String,
    overlap_nanos: i64,
    page_size: u32,
    /// Spans stored by this feed that may be read again: identity to (start,
    /// payload hash).
    recent: HashMap<(String, String), (i64, String)>,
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

    /// Read everything new from `from` into `into`, then move the watermark
    /// to the latest span start seen.
    pub async fn poll(
        &mut self,
        from: &dyn SpanSource,
        into: &dyn FactStore,
    ) -> Result<IngestStats, StoreError> {
        let mut cp = into.get_checkpoint(&self.source).await?;
        let since = (cp.watermark_unix_nano - self.overlap_nanos).max(0);
        let mut total = IngestStats::default();
        let mut watermark = cp.watermark_unix_nano;
        let mut after: Option<SpanPosition> = None;
        loop {
            let page = from.page(since, after.as_ref(), self.page_size).await?;
            let Some(last) = page.last() else { break };
            after = Some(SpanPosition::of(last));
            watermark = watermark.max(page.iter().map(|s| s.start_unix_nano).max().unwrap_or(0));
            let full = page.len() as u32 >= self.page_size;
            let mut fresh = Vec::new();
            for s in page {
                let key = (s.trace_id.clone(), s.span_id.clone());
                let hash = SpanFact::from_raw(&s).payload_hash;
                if self.recent.get(&key).map(|(_, h)| h) == Some(&hash) {
                    continue;
                }
                self.recent.insert(key, (s.start_unix_nano, hash));
                fresh.push(s);
            }
            let stats = ingest(into, &fresh).await?;
            add(&mut total, &stats);
            if !full {
                break;
            }
        }
        let next_since = (watermark - self.overlap_nanos).max(0);
        self.recent.retain(|_, (start, _)| *start >= next_since);
        cp.watermark_unix_nano = watermark;
        cp.overlap_nanos = self.overlap_nanos;
        cp.spans_seen += total.spans_inserted;
        cp.events_seen += total.events_inserted;
        cp.conflicts_seen += total.spans_quarantined + total.events_quarantined;
        into.set_checkpoint(&self.source, &cp).await?;
        Ok(total)
    }
}

fn add(total: &mut IngestStats, s: &IngestStats) {
    total.spans_inserted += s.spans_inserted;
    total.spans_duplicate += s.spans_duplicate;
    total.spans_quarantined += s.spans_quarantined;
    total.events_inserted += s.events_inserted;
    total.events_duplicate += s.events_duplicate;
    total.events_quarantined += s.events_quarantined;
}
