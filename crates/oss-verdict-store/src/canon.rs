//! Canonicalization for the dedup layer: a stable payload hash per span, a
//! stable id per semantic event, and extraction of the typed fact columns.
//!
//! All of this is pure so it can be unit-tested without ClickHouse or Postgres.
//! The payload hash is what distinguishes a harmless redelivery (same bytes)
//! from a genuine conflict (same identity, different payload) — the layer never
//! silently picks a winner with `argMax`.

use crate::otlp::{RawEvent, RawSpan};
use oss_verdict_schema::attrs::{gen_ai, local, span, supabuild};
use oss_verdict_schema::jcs;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Domain separators so a span hash can never collide with an event id.
const SPAN_DOMAIN: &str = "supabuild.span-fact.v1";
const EVENT_ID_DOMAIN: &str = "supabuild.event-id.v1";
const EVENT_PAYLOAD_DOMAIN: &str = "supabuild.event-fact.v1";

fn sha256_hex(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
        h.update([0u8]); // length-independent domain separation
    }
    hex::encode(h.finalize())
}

fn attrs_to_value(attrs: &BTreeMap<String, String>) -> Value {
    let mut m = Map::new();
    for (k, v) in attrs {
        m.insert(k.clone(), Value::String(v.clone()));
    }
    Value::Object(m)
}

/// `sha256:<hex>` over the canonical (JCS) form of everything that must match
/// on a true redelivery of a span.
pub fn span_payload_hash(s: &RawSpan) -> String {
    let body = json!({
        "span_name": s.span_name,
        "service_name": s.service_name,
        "parent_span_id": s.parent_span_id,
        "start_unix_nano": s.start_unix_nano,
        "end_unix_nano": s.end_unix_nano,
        "attributes": attrs_to_value(&s.attributes),
    });
    let canon = jcs::canonicalize(&body).expect("finite json");
    format!(
        "sha256:{}",
        sha256_hex(&[SPAN_DOMAIN.as_bytes(), canon.as_bytes()])
    )
}

/// `sha256:<hex>` over the canonical form of a semantic event's payload.
pub fn event_payload_hash(e: &RawEvent) -> String {
    let body = json!({
        "event_name": e.event_name,
        "time_unix_nano": e.time_unix_nano,
        "attributes": attrs_to_value(&e.attributes),
    });
    let canon = jcs::canonicalize(&body).expect("finite json");
    format!(
        "sha256:{}",
        sha256_hex(&[EVENT_PAYLOAD_DOMAIN.as_bytes(), canon.as_bytes()])
    )
}

/// Stable id for a semantic event. OTel span events have no native id, so this
/// is derived from the owning span, the event name and the event's
/// `supabuild.idempotency_key`. It is independent of array position, so the
/// same event dedups whether it arrives first, last, or twice.
pub fn stable_event_id(e: &RawEvent) -> String {
    let idem = e
        .attributes
        .get(supabuild::IDEMPOTENCY_KEY)
        .map(String::as_str)
        .unwrap_or("");
    format!(
        "evt_{}",
        sha256_hex(&[
            EVENT_ID_DOMAIN.as_bytes(),
            e.trace_id.as_bytes(),
            e.span_id.as_bytes(),
            e.event_name.as_bytes(),
            idem.as_bytes(),
        ])
    )
}

fn get(attrs: &BTreeMap<String, String>, k: &str) -> Option<String> {
    attrs.get(k).cloned()
}
fn get_i64(attrs: &BTreeMap<String, String>, k: &str) -> Option<i64> {
    attrs.get(k).and_then(|v| v.parse().ok())
}
fn get_f64(attrs: &BTreeMap<String, String>, k: &str) -> Option<f64> {
    attrs.get(k).and_then(|v| v.parse().ok())
}

/// The typed, deduplicated fact for one span identity.
#[derive(Debug, Clone, PartialEq)]
pub struct SpanFact {
    pub trace_id: String,
    pub span_id: String,
    pub payload_hash: String,
    pub service_name: String,
    pub span_name: String,
    pub parent_span_id: String,
    pub is_model_call: bool,
    pub thread_id: Option<String>,
    pub run_id: Option<String>,
    pub step_id: Option<String>,
    pub agent_role: Option<String>,
    pub team_id: Option<String>,
    pub project_id: Option<String>,
    pub model: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cached_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub cost_source: Option<String>,
    pub contract_id: Option<String>,
    pub check_id: Option<String>,
    pub verdict: Option<String>,
    pub confidence: Option<f64>,
    pub idempotency_key: Option<String>,
    pub start_unix_nano: i64,
    pub end_unix_nano: i64,
}

impl SpanFact {
    pub fn from_raw(s: &RawSpan) -> Self {
        let a = &s.attributes;
        let is_model_call = s.span_name.starts_with(span::CHAT_PREFIX);
        let model = get(a, gen_ai::RESPONSE_MODEL)
            .or_else(|| get(a, gen_ai::REQUEST_MODEL))
            .or_else(|| {
                s.span_name
                    .strip_prefix(span::CHAT_PREFIX)
                    .map(str::to_owned)
            });
        SpanFact {
            trace_id: s.trace_id.clone(),
            span_id: s.span_id.clone(),
            payload_hash: span_payload_hash(s),
            service_name: s.service_name.clone(),
            span_name: s.span_name.clone(),
            parent_span_id: s.parent_span_id.clone(),
            is_model_call,
            thread_id: get(a, supabuild::THREAD_ID),
            run_id: get(a, supabuild::RUN_ID),
            step_id: get(a, supabuild::STEP_ID),
            agent_role: get(a, supabuild::AGENT_ROLE),
            team_id: get(a, supabuild::TEAM_ID),
            project_id: get(a, supabuild::PROJECT_ID),
            model,
            input_tokens: get_i64(a, gen_ai::USAGE_INPUT_TOKENS),
            output_tokens: get_i64(a, gen_ai::USAGE_OUTPUT_TOKENS),
            cached_tokens: get_i64(a, gen_ai::USAGE_CACHED_TOKENS_OPEN),
            cost_usd: get_f64(a, supabuild::COST_USD),
            cost_source: get(a, supabuild::COST_SOURCE),
            contract_id: get(a, supabuild::CONTRACT_ID).or_else(|| get(a, local::CONTRACT_ID)),
            check_id: get(a, local::CHECK_ID),
            verdict: get(a, local::VERDICT),
            confidence: get_f64(a, local::CONFIDENCE),
            idempotency_key: get(a, supabuild::IDEMPOTENCY_KEY),
            start_unix_nano: s.start_unix_nano,
            end_unix_nano: s.end_unix_nano,
        }
    }

    /// The conflicting payload captured for the quarantine table.
    pub fn conflict_payload(&self) -> Value {
        json!({
            "span_name": self.span_name,
            "service_name": self.service_name,
            "payload_hash": self.payload_hash,
            "idempotency_key": self.idempotency_key,
        })
    }
}

/// The typed, deduplicated fact for one semantic event.
#[derive(Debug, Clone, PartialEq)]
pub struct EventFact {
    pub event_id: String,
    pub trace_id: String,
    pub span_id: String,
    pub event_name: String,
    pub payload_hash: String,
    pub thread_id: Option<String>,
    pub team_id: Option<String>,
    pub project_id: Option<String>,
    pub episode_id: Option<String>,
    pub event_type: Option<String>,
    pub actor: Option<String>,
    pub head_commit: Option<String>,
    pub contract_id: Option<String>,
    pub cites: Option<String>,
    pub post_acceptance: Option<bool>,
    pub digest: Option<String>,
    pub author_model: Option<String>,
    pub idempotency_key: Option<String>,
    pub time_unix_nano: i64,
}

impl EventFact {
    /// `thread_id` is not on an event, so the owning span's thread is passed in.
    pub fn from_raw(e: &RawEvent, thread_id: Option<String>) -> Self {
        let a = &e.attributes;
        EventFact {
            event_id: stable_event_id(e),
            trace_id: e.trace_id.clone(),
            span_id: e.span_id.clone(),
            event_name: e.event_name.clone(),
            payload_hash: event_payload_hash(e),
            thread_id,
            team_id: get(a, supabuild::TEAM_ID),
            project_id: get(a, supabuild::PROJECT_ID),
            episode_id: get(a, local::EPISODE_ID),
            event_type: get(a, local::TYPE),
            actor: get(a, local::ACTOR),
            head_commit: get(a, local::HEAD_COMMIT),
            contract_id: get(a, local::CONTRACT_ID).or_else(|| get(a, supabuild::CONTRACT_ID)),
            cites: get(a, local::CITES),
            post_acceptance: a.get(local::POST_ACCEPTANCE).and_then(|v| v.parse().ok()),
            digest: get(a, local::DIGEST),
            author_model: get(a, local::AUTHOR_MODEL),
            idempotency_key: get(a, supabuild::IDEMPOTENCY_KEY),
            time_unix_nano: e.time_unix_nano,
        }
    }

    pub fn conflict_payload(&self) -> Value {
        json!({
            "event_name": self.event_name,
            "payload_hash": self.payload_hash,
            "idempotency_key": self.idempotency_key,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(name: &str, idem: &str, cost: &str) -> RawSpan {
        let mut attributes = BTreeMap::new();
        attributes.insert(supabuild::THREAD_ID.into(), "thr_1".into());
        attributes.insert(supabuild::IDEMPOTENCY_KEY.into(), idem.into());
        attributes.insert(supabuild::COST_USD.into(), cost.into());
        RawSpan {
            trace_id: "t1".into(),
            span_id: "s1".into(),
            parent_span_id: String::new(),
            span_name: name.into(),
            service_name: "adam".into(),
            start_unix_nano: 1,
            end_unix_nano: 2,
            attributes,
            events: vec![],
        }
    }

    #[test]
    fn identical_spans_hash_the_same_conflicting_one_differs() {
        let a = span("chat claude-opus-5.5", "k", "0.42");
        let b = span("chat claude-opus-5.5", "k", "0.42");
        let c = span("chat claude-opus-5.5", "k", "0.99");
        assert_eq!(span_payload_hash(&a), span_payload_hash(&b));
        assert_ne!(span_payload_hash(&a), span_payload_hash(&c));
    }

    #[test]
    fn model_call_extracts_model_and_idem() {
        let f = SpanFact::from_raw(&span("chat claude-opus-5.5", "k", "0.42"));
        assert!(f.is_model_call);
        assert_eq!(f.model.as_deref(), Some("claude-opus-5.5"));
        assert_eq!(f.idempotency_key.as_deref(), Some("k"));
        assert_eq!(f.cost_usd, Some(0.42));
    }

    #[test]
    fn stable_event_id_is_position_independent_and_distinct_per_key() {
        let mut e1 = RawEvent {
            trace_id: "t".into(),
            span_id: "s".into(),
            event_name: "supabuild.interruption".into(),
            time_unix_nano: 1,
            attributes: BTreeMap::new(),
        };
        e1.attributes
            .insert(supabuild::IDEMPOTENCY_KEY.into(), "k1".into());
        let mut e2 = e1.clone();
        e2.attributes
            .insert(supabuild::IDEMPOTENCY_KEY.into(), "k2".into());
        // same event, recomputed later: same id
        assert_eq!(stable_event_id(&e1), stable_event_id(&e1.clone()));
        // different idempotency key: different id
        assert_ne!(stable_event_id(&e1), stable_event_id(&e2));
    }
}
