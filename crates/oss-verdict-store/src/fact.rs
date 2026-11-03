//! The canonical fact store: the dedup/quarantine/checkpoint seam that turns
//! at-least-once raw OTel into exactly-once service state.
//!
//! [`FactStore`] is the trait; [`MemFactStore`] is an in-memory implementation
//! used in tests, and [`crate::pg::PgFactStore`] is the Postgres one. The
//! [`ingest`] helper drives a batch of raw spans through either, recording the
//! outcome of each span and event.

use crate::canon::{EventFact, SpanFact};
use crate::otlp::RawSpan;
use crate::StoreError;
use async_trait::async_trait;

/// What happened when a fact was offered to the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertOutcome {
    /// First time this identity was seen; stored.
    Inserted,
    /// Already recorded: the same payload as the stored fact, or a conflicting
    /// payload that is already in quarantine. A harmless redelivery.
    DuplicateIdentical,
    /// Same identity, a new conflicting payload: quarantined, not overwritten.
    Quarantined,
}

/// The incremental-extraction watermark for one source.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Checkpoint {
    pub watermark_unix_nano: i64,
    pub overlap_nanos: i64,
    pub spans_seen: i64,
    pub events_seen: i64,
    pub conflicts_seen: i64,
}

/// A quarantined span conflict, visible to operators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanConflict {
    pub trace_id: String,
    pub span_id: String,
    pub existing_payload_hash: String,
    pub conflicting_payload_hash: String,
}

/// A quarantined event conflict, visible to operators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventConflict {
    pub event_id: String,
    pub existing_payload_hash: String,
    pub conflicting_payload_hash: String,
}

/// Canonical state built from raw OTel. Implementations must be idempotent:
/// offering the same fact twice is `DuplicateIdentical`, never a second row.
#[async_trait]
pub trait FactStore: Send + Sync + 'static {
    async fn upsert_span(&self, fact: &SpanFact) -> Result<UpsertOutcome, StoreError>;
    async fn upsert_event(&self, fact: &EventFact) -> Result<UpsertOutcome, StoreError>;

    /// Count of distinct span identities stored.
    async fn span_count(&self) -> Result<i64, StoreError>;
    /// Count of distinct model calls, deduped on `supabuild.idempotency_key`:
    /// a retried attempt arriving as two span ids counts once. A call without
    /// a key counts once per span.
    async fn model_call_count(&self) -> Result<i64, StoreError>;
    /// All quarantined span conflicts, each recorded once.
    async fn span_conflicts(&self) -> Result<Vec<SpanConflict>, StoreError>;
    /// All quarantined event conflicts, each recorded once.
    async fn event_conflicts(&self) -> Result<Vec<EventConflict>, StoreError>;

    async fn get_checkpoint(&self, source: &str) -> Result<Checkpoint, StoreError>;
    async fn set_checkpoint(&self, source: &str, cp: &Checkpoint) -> Result<(), StoreError>;
}

/// Outcome tallies for one [`ingest`] batch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IngestStats {
    pub spans_inserted: i64,
    pub spans_duplicate: i64,
    pub spans_quarantined: i64,
    pub events_inserted: i64,
    pub events_duplicate: i64,
    pub events_quarantined: i64,
}

impl IngestStats {
    fn record_span(&mut self, o: UpsertOutcome) {
        match o {
            UpsertOutcome::Inserted => self.spans_inserted += 1,
            UpsertOutcome::DuplicateIdentical => self.spans_duplicate += 1,
            UpsertOutcome::Quarantined => self.spans_quarantined += 1,
        }
    }
    fn record_event(&mut self, o: UpsertOutcome) {
        match o {
            UpsertOutcome::Inserted => self.events_inserted += 1,
            UpsertOutcome::DuplicateIdentical => self.events_duplicate += 1,
            UpsertOutcome::Quarantined => self.events_quarantined += 1,
        }
    }
}

/// Drive a batch of raw spans (with their events) through a [`FactStore`].
/// Safe to call on overlapping rescans: redelivered facts come back
/// `DuplicateIdentical`.
pub async fn ingest<S: FactStore + ?Sized>(
    store: &S,
    spans: &[RawSpan],
) -> Result<IngestStats, StoreError> {
    let mut stats = IngestStats::default();
    for s in spans {
        let span_fact = SpanFact::from_raw(s);
        stats.record_span(store.upsert_span(&span_fact).await?);
        for e in &s.events {
            let event_fact = EventFact::from_raw(e, span_fact.thread_id.clone());
            stats.record_event(store.upsert_event(&event_fact).await?);
        }
    }
    Ok(stats)
}

/// Quarantine a conflict unless the same one is already recorded.
fn record_once<T: PartialEq>(list: &mut Vec<T>, conflict: T) -> UpsertOutcome {
    if list.contains(&conflict) {
        UpsertOutcome::DuplicateIdentical
    } else {
        list.push(conflict);
        UpsertOutcome::Quarantined
    }
}

/// In-memory [`FactStore`] for tests. Mirrors the Postgres insert-only +
/// quarantine semantics.
#[derive(Default)]
pub struct MemFactStore {
    spans: std::sync::Mutex<std::collections::HashMap<(String, String), SpanFact>>,
    events: std::sync::Mutex<std::collections::HashMap<String, EventFact>>,
    conflicts: std::sync::Mutex<Vec<SpanConflict>>,
    event_conflicts: std::sync::Mutex<Vec<EventConflict>>,
    checkpoints: std::sync::Mutex<std::collections::HashMap<String, Checkpoint>>,
}

impl MemFactStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl FactStore for MemFactStore {
    async fn upsert_span(&self, fact: &SpanFact) -> Result<UpsertOutcome, StoreError> {
        let mut spans = self.spans.lock().expect("lock");
        let key = (fact.trace_id.clone(), fact.span_id.clone());
        match spans.get(&key) {
            None => {
                spans.insert(key, fact.clone());
                Ok(UpsertOutcome::Inserted)
            }
            Some(existing) if existing.payload_hash == fact.payload_hash => {
                Ok(UpsertOutcome::DuplicateIdentical)
            }
            Some(existing) => Ok(record_once(
                &mut self.conflicts.lock().expect("lock"),
                SpanConflict {
                    trace_id: fact.trace_id.clone(),
                    span_id: fact.span_id.clone(),
                    existing_payload_hash: existing.payload_hash.clone(),
                    conflicting_payload_hash: fact.payload_hash.clone(),
                },
            )),
        }
    }

    async fn upsert_event(&self, fact: &EventFact) -> Result<UpsertOutcome, StoreError> {
        let mut events = self.events.lock().expect("lock");
        match events.get(&fact.event_id) {
            None => {
                events.insert(fact.event_id.clone(), fact.clone());
                Ok(UpsertOutcome::Inserted)
            }
            Some(existing) if existing.payload_hash == fact.payload_hash => {
                Ok(UpsertOutcome::DuplicateIdentical)
            }
            Some(existing) => Ok(record_once(
                &mut self.event_conflicts.lock().expect("lock"),
                EventConflict {
                    event_id: fact.event_id.clone(),
                    existing_payload_hash: existing.payload_hash.clone(),
                    conflicting_payload_hash: fact.payload_hash.clone(),
                },
            )),
        }
    }

    async fn span_count(&self) -> Result<i64, StoreError> {
        Ok(self.spans.lock().expect("lock").len() as i64)
    }

    async fn model_call_count(&self) -> Result<i64, StoreError> {
        let spans = self.spans.lock().expect("lock");
        let keys: std::collections::HashSet<String> = spans
            .values()
            .filter(|f| f.is_model_call)
            .map(|f| match &f.idempotency_key {
                Some(k) => format!("key:{k}"),
                None => format!("span:{}:{}", f.trace_id, f.span_id),
            })
            .collect();
        Ok(keys.len() as i64)
    }

    async fn span_conflicts(&self) -> Result<Vec<SpanConflict>, StoreError> {
        Ok(self.conflicts.lock().expect("lock").clone())
    }

    async fn event_conflicts(&self) -> Result<Vec<EventConflict>, StoreError> {
        Ok(self.event_conflicts.lock().expect("lock").clone())
    }

    async fn get_checkpoint(&self, source: &str) -> Result<Checkpoint, StoreError> {
        Ok(self
            .checkpoints
            .lock()
            .expect("lock")
            .get(source)
            .cloned()
            .unwrap_or_default())
    }

    async fn set_checkpoint(&self, source: &str, cp: &Checkpoint) -> Result<(), StoreError> {
        self.checkpoints
            .lock()
            .expect("lock")
            .insert(source.to_owned(), cp.clone());
        Ok(())
    }
}
