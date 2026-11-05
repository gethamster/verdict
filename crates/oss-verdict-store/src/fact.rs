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
use chrono::{DateTime, Utc};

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
pub trait FactStore: Send + Sync {
    async fn upsert_span(&self, fact: &SpanFact) -> Result<UpsertOutcome, StoreError>;
    async fn upsert_event(&self, fact: &EventFact) -> Result<UpsertOutcome, StoreError>;

    /// Count of distinct span identities stored.
    async fn span_count(&self) -> Result<i64, StoreError>;
    /// Count of distinct model calls, deduped on `verdict.idempotency_key`:
    /// a retried attempt arriving as two span ids counts once. A call without
    /// a key counts once per span.
    async fn model_call_count(&self) -> Result<i64, StoreError>;
    /// All quarantined span conflicts, each recorded once.
    async fn span_conflicts(&self) -> Result<Vec<SpanConflict>, StoreError>;
    /// All quarantined event conflicts, each recorded once.
    async fn event_conflicts(&self) -> Result<Vec<EventConflict>, StoreError>;

    async fn get_checkpoint(&self, source: &str) -> Result<Checkpoint, StoreError>;
    /// Save `cp`. A stored watermark never moves back: an earlier one keeps
    /// the stored value.
    async fn set_checkpoint(&self, source: &str, cp: &Checkpoint) -> Result<(), StoreError>;

    /// What the traces say about one thread.
    async fn thread_summary(&self, thread_id: &str) -> Result<ThreadSummary, StoreError>;

    /// The `verdict.correction` events marked `post_acceptance` that have a
    /// thread and a time, in the order this store first stored them; with
    /// `since`, only those first stored at or after it, by this store's clock.
    async fn corrections_after_acceptance(
        &self,
        since: Option<DateTime<Utc>>,
    ) -> Result<Vec<TraceCorrection>, StoreError>;
}

/// Accepted work that a trace says had to be corrected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceCorrection {
    pub event_id: String,
    pub thread_id: String,
    pub cites: Option<String>,
    pub time_unix_nano: i64,
    /// When this store first stored the event, by the store's own clock.
    pub seen_at: DateTime<Utc>,
}

/// What the traces say about one thread (`verdict.thread.id`, else
/// `gen_ai.conversation.id`): its spans, its model calls (each counted once,
/// by `verdict.idempotency_key` when spans carry one, with the usage of the
/// attempt that reported it), the checks its spans report, and its events.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ThreadSummary {
    pub thread_id: String,
    pub spans: i64,
    pub model_calls: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    /// Total cost, when any call reported one (`verdict.cost.usd`); no
    /// OpenTelemetry convention covers cost yet.
    pub cost_usd: Option<f64>,
    /// Every model the thread called, sorted.
    pub models: Vec<String>,
    /// Spans that carry `check.id` (normally `verdict.check`), in time order.
    pub checks: Vec<TraceCheck>,
    /// How many of each event, by name.
    pub events: std::collections::BTreeMap<String, i64>,
    /// `verdict.correction` events marked `post_acceptance`: accepted work
    /// that had to be corrected.
    pub corrections_after_acceptance: i64,
    pub first_unix_nano: Option<i64>,
    pub last_unix_nano: Option<i64>,
}

/// A check result reported by a span.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TraceCheck {
    pub contract_id: Option<String>,
    pub check_id: String,
    pub verdict: Option<String>,
    pub confidence: Option<f64>,
    pub start_unix_nano: i64,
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
    pub(crate) fn record_span(&mut self, o: UpsertOutcome) {
        match o {
            UpsertOutcome::Inserted => self.spans_inserted += 1,
            UpsertOutcome::DuplicateIdentical => self.spans_duplicate += 1,
            UpsertOutcome::Quarantined => self.spans_quarantined += 1,
        }
    }
    pub(crate) fn record_event(&mut self, o: UpsertOutcome) {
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
    /// When each event was first stored.
    seen: std::sync::Mutex<std::collections::HashMap<String, DateTime<Utc>>>,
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
                self.seen
                    .lock()
                    .expect("lock")
                    .insert(fact.event_id.clone(), Utc::now());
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
            .map(call_key)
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
        let mut all = self.checkpoints.lock().expect("lock");
        // The watermark never moves back, whoever writes it.
        let watermark = all.get(source).map_or(cp.watermark_unix_nano, |old| {
            old.watermark_unix_nano.max(cp.watermark_unix_nano)
        });
        all.insert(
            source.to_owned(),
            Checkpoint {
                watermark_unix_nano: watermark,
                ..cp.clone()
            },
        );
        Ok(())
    }

    async fn thread_summary(&self, thread_id: &str) -> Result<ThreadSummary, StoreError> {
        let mine = |t: &Option<String>| t.as_deref() == Some(thread_id);
        let mut spans: Vec<SpanFact> = self
            .spans
            .lock()
            .expect("lock")
            .values()
            .filter(|f| mine(&f.thread_id))
            .cloned()
            .collect();
        spans.sort_by(|a, b| (a.start_unix_nano, &a.span_id).cmp(&(b.start_unix_nano, &b.span_id)));
        let mut s = ThreadSummary {
            thread_id: thread_id.to_owned(),
            spans: spans.len() as i64,
            first_unix_nano: spans.iter().map(|f| f.start_unix_nano).min(),
            last_unix_nano: spans.iter().map(|f| f.end_unix_nano).max(),
            ..Default::default()
        };
        // One model call per key. Its usage is the earliest attempt that
        // reported any: a failed first attempt usually reports none.
        let mut calls = std::collections::BTreeSet::new();
        let mut by_usage: Vec<&SpanFact> = spans.iter().filter(|f| f.is_model_call).collect();
        by_usage.sort_by_key(|f| !has_usage(f));
        for f in by_usage {
            if !calls.insert(call_key(f)) {
                continue;
            }
            s.model_calls += 1;
            s.input_tokens += f.input_tokens.unwrap_or(0);
            s.output_tokens += f.output_tokens.unwrap_or(0);
            s.cached_tokens += f.cached_tokens.unwrap_or(0);
            if let Some(c) = f.cost_usd {
                *s.cost_usd.get_or_insert(0.0) += c;
            }
        }
        let models: std::collections::BTreeSet<String> = spans
            .iter()
            .filter(|f| f.is_model_call)
            .filter_map(|f| f.model.clone())
            .collect();
        s.models = models.into_iter().collect();
        s.checks = spans
            .iter()
            .filter_map(|f| {
                Some(TraceCheck {
                    contract_id: f.contract_id.clone(),
                    check_id: f.check_id.clone()?,
                    verdict: f.verdict.clone(),
                    confidence: f.confidence,
                    start_unix_nano: f.start_unix_nano,
                })
            })
            .collect();
        for e in self.events.lock().expect("lock").values() {
            if !mine(&e.thread_id) {
                continue;
            }
            *s.events.entry(e.event_name.clone()).or_default() += 1;
            if e.event_name == oss_verdict_schema::attrs::event::CORRECTION
                && e.post_acceptance == Some(true)
            {
                s.corrections_after_acceptance += 1;
            }
        }
        Ok(s)
    }

    async fn corrections_after_acceptance(
        &self,
        since: Option<DateTime<Utc>>,
    ) -> Result<Vec<TraceCorrection>, StoreError> {
        let mut out: Vec<TraceCorrection> = self
            .corrections()
            .into_iter()
            .filter(|c| since.is_none_or(|t| c.seen_at >= t))
            .collect();
        out.sort_by(|a, b| (a.seen_at, &a.event_id).cmp(&(b.seen_at, &b.event_id)));
        Ok(out)
    }
}

impl MemFactStore {
    fn corrections(&self) -> Vec<TraceCorrection> {
        let seen = self.seen.lock().expect("lock");
        self.events
            .lock()
            .expect("lock")
            .values()
            .filter(|e| {
                e.event_name == oss_verdict_schema::attrs::event::CORRECTION
                    && e.post_acceptance == Some(true)
            })
            .filter_map(|e| {
                Some(TraceCorrection {
                    event_id: e.event_id.clone(),
                    thread_id: e.thread_id.clone()?,
                    cites: e.cites.clone(),
                    time_unix_nano: e.time_unix_nano,
                    seen_at: seen[&e.event_id],
                })
            })
            .collect()
    }
}

/// Whether a span reports any usage.
fn has_usage(f: &SpanFact) -> bool {
    f.input_tokens.is_some() || f.output_tokens.is_some() || f.cost_usd.is_some()
}

/// What makes two model-call spans the same call: the idempotency key, else
/// the span itself.
fn call_key(f: &SpanFact) -> String {
    match &f.idempotency_key {
        Some(k) => format!("key:{k}"),
        None => format!("span:{}:{}", f.trace_id, f.span_id),
    }
}
