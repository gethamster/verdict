//! Canonicalization for the dedup layer: a stable payload hash per span, a
//! stable id per semantic event, and extraction of the typed fact columns.
//!
//! All of this is pure so it can be unit-tested without ClickHouse or Postgres.
//! The payload hash is what distinguishes a harmless redelivery (same bytes)
//! from a genuine conflict (same identity, different payload) — the layer never
//! silently picks a winner with `argMax`.

use crate::otlp::{RawEvent, RawSpan};
use oss_verdict_schema::attrs::{gen_ai, local, span, verdict};
use oss_verdict_schema::jcs;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Domain separators so a span hash can never collide with an event id. They
/// keep the project's original name: changing them would change every stored
/// hash, so a re-read span would look like a conflicting copy.
const SPAN_DOMAIN: &str = "supabuild.span-fact.v1";
const EVENT_ID_DOMAIN: &str = "supabuild.event-id.v1";
const EVENT_PAYLOAD_DOMAIN: &str = "supabuild.event-fact.v1";

/// SHA-256 over length-prefixed parts, so no two different part lists can
/// produce the same byte stream.
fn sha256_hex(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_be_bytes());
        h.update(p);
    }
    hex::encode(h.finalize())
}

fn hash_body(domain: &str, body: &Value) -> String {
    let canon = jcs::canonicalize(body).expect("bodies hold only strings");
    format!(
        "sha256:{}",
        sha256_hex(&[domain.as_bytes(), canon.as_bytes()])
    )
}

fn attrs_to_value(attrs: &BTreeMap<String, String>) -> Value {
    let mut m = Map::new();
    for (k, v) in attrs {
        m.insert(k.clone(), Value::String(v.clone()));
    }
    Value::Object(m)
}

/// Everything that must match on a true redelivery of a span. Nanosecond
/// times are strings: JCS numbers are doubles and would round them.
pub fn span_body(s: &RawSpan) -> Value {
    json!({
        "span_name": s.span_name,
        "service_name": s.service_name,
        "parent_span_id": s.parent_span_id,
        "start_unix_nano": s.start_unix_nano.to_string(),
        "end_unix_nano": s.end_unix_nano.to_string(),
        "attributes": attrs_to_value(&s.attributes),
    })
}

/// Everything that must match on a true redelivery of a semantic event.
pub fn event_body(e: &RawEvent) -> Value {
    json!({
        "event_name": e.event_name,
        "time_unix_nano": e.time_unix_nano.to_string(),
        "attributes": attrs_to_value(&e.attributes),
    })
}

/// `sha256:<hex>` over the canonical (JCS) form of [`span_body`].
pub fn span_payload_hash(s: &RawSpan) -> String {
    hash_body(SPAN_DOMAIN, &span_body(s))
}

/// `sha256:<hex>` over the canonical form of [`event_body`].
pub fn event_payload_hash(e: &RawEvent) -> String {
    hash_body(EVENT_PAYLOAD_DOMAIN, &event_body(e))
}

/// Stable id for a semantic event. OTel span events have no native id, so this
/// is derived from the owning span, the event name and the event's
/// `verdict.idempotency_key`, independent of array position. An event
/// without a key is identified by its time instead, so two same-named events
/// on one span stay two events.
pub fn stable_event_id(e: &RawEvent) -> String {
    let time;
    let (kind, disambiguator): (&[u8], &[u8]) = match e.attributes.get(verdict::IDEMPOTENCY_KEY) {
        Some(k) => (b"key", k.as_bytes()),
        None => {
            time = e.time_unix_nano.to_string();
            (b"time", time.as_bytes())
        }
    };
    format!(
        "evt_{}",
        sha256_hex(&[
            EVENT_ID_DOMAIN.as_bytes(),
            e.trace_id.as_bytes(),
            e.span_id.as_bytes(),
            e.event_name.as_bytes(),
            kind,
            disambiguator,
        ])
    )
}

fn get(attrs: &BTreeMap<String, String>, k: &str) -> Option<String> {
    attrs.get(k).cloned()
}
fn get_i64(attrs: &BTreeMap<String, String>, k: &str) -> Option<i64> {
    attrs.get(k).and_then(|v| v.parse().ok())
}
/// A finite number, or `None`. The raw string stays in the stored payload.
fn get_f64(attrs: &BTreeMap<String, String>, k: &str) -> Option<f64> {
    attrs
        .get(k)
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|f| f.is_finite())
}

/// The typed, deduplicated fact for one span identity.
#[derive(Debug, Clone, PartialEq)]
pub struct SpanFact {
    pub trace_id: String,
    pub span_id: String,
    pub payload_hash: String,
    /// The hashed body, kept so a quarantined conflict shows what differed.
    pub payload: Value,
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

/// `gen_ai.operation.name` values that are model calls.
const MODEL_OPERATIONS: [&str; 3] = ["chat", "text_completion", "generate_content"];

impl SpanFact {
    pub fn from_raw(s: &RawSpan) -> Self {
        let a = &s.attributes;
        // GenAI inference operations, by the conventions' operation name. A
        // span with no operation name is a model call when its name is the
        // conventions' `chat {model}` or it names the model it requested
        // (Claude Code's `claude_code.llm_request`, for example).
        let is_model_call = match get(a, gen_ai::OPERATION_NAME).as_deref() {
            Some(op) => MODEL_OPERATIONS.contains(&op),
            None => {
                s.span_name.starts_with(span::CHAT_PREFIX)
                    || get(a, gen_ai::REQUEST_MODEL).is_some()
            }
        };
        let model = get(a, gen_ai::RESPONSE_MODEL)
            .or_else(|| get(a, gen_ai::REQUEST_MODEL))
            .or_else(|| {
                // `{operation} {model}`, the conventions' span name.
                let (op, model) = s.span_name.split_once(' ')?;
                (is_model_call && MODEL_OPERATIONS.contains(&op) && !model.is_empty())
                    .then(|| model.to_owned())
            });
        let payload = span_body(s);
        SpanFact {
            trace_id: s.trace_id.clone(),
            span_id: s.span_id.clone(),
            payload_hash: hash_body(SPAN_DOMAIN, &payload),
            payload,
            service_name: s.service_name.clone(),
            span_name: s.span_name.clone(),
            parent_span_id: s.parent_span_id.clone(),
            is_model_call,
            thread_id: get(a, verdict::THREAD_ID).or_else(|| get(a, gen_ai::CONVERSATION_ID)),
            run_id: get(a, verdict::RUN_ID),
            step_id: get(a, verdict::STEP_ID),
            agent_role: get(a, verdict::AGENT_ROLE),
            team_id: get(a, verdict::TEAM_ID),
            project_id: get(a, verdict::PROJECT_ID),
            model,
            // The GenAI usage names, else the plain names some
            // instrumentations use instead.
            input_tokens: get_i64(a, gen_ai::USAGE_INPUT_TOKENS)
                .or_else(|| get_i64(a, local::INPUT_TOKENS)),
            output_tokens: get_i64(a, gen_ai::USAGE_OUTPUT_TOKENS)
                .or_else(|| get_i64(a, local::OUTPUT_TOKENS)),
            cached_tokens: get_i64(a, gen_ai::USAGE_CACHED_TOKENS_OPEN)
                .or_else(|| get_i64(a, local::CACHE_READ_TOKENS)),
            cost_usd: get_f64(a, verdict::COST_USD),
            cost_source: get(a, verdict::COST_SOURCE),
            contract_id: get(a, verdict::CONTRACT_ID).or_else(|| get(a, local::CONTRACT_ID)),
            check_id: get(a, local::CHECK_ID),
            verdict: get(a, local::CHECK_RESULT),
            confidence: get_f64(a, local::CONFIDENCE),
            idempotency_key: get(a, verdict::IDEMPOTENCY_KEY),
            start_unix_nano: s.start_unix_nano,
            end_unix_nano: s.end_unix_nano,
        }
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
    /// The hashed body, kept so a quarantined conflict shows what differed.
    pub payload: Value,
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
        let payload = event_body(e);
        EventFact {
            event_id: stable_event_id(e),
            trace_id: e.trace_id.clone(),
            span_id: e.span_id.clone(),
            event_name: e.event_name.clone(),
            payload_hash: hash_body(EVENT_PAYLOAD_DOMAIN, &payload),
            payload,
            thread_id,
            team_id: get(a, verdict::TEAM_ID),
            project_id: get(a, verdict::PROJECT_ID),
            episode_id: get(a, local::EPISODE_ID),
            event_type: get(a, local::TYPE),
            actor: get(a, local::ACTOR),
            head_commit: get(a, local::HEAD_COMMIT),
            contract_id: get(a, local::CONTRACT_ID).or_else(|| get(a, verdict::CONTRACT_ID)),
            cites: get(a, local::CITES),
            post_acceptance: a.get(local::POST_ACCEPTANCE).and_then(|v| v.parse().ok()),
            digest: get(a, local::DIGEST),
            author_model: get(a, local::AUTHOR_MODEL),
            idempotency_key: get(a, verdict::IDEMPOTENCY_KEY),
            time_unix_nano: e.time_unix_nano,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spans shaped like Claude Code's: no operation name on the model call,
    /// plain token names, and the session as `gen_ai.conversation.id`.
    #[test]
    fn claude_code_spans_count_their_model_calls() {
        let cc = |name: &str, extra: &[(&str, &str)]| {
            let mut attributes = BTreeMap::new();
            attributes.insert(gen_ai::CONVERSATION_ID.into(), "sess-1".into());
            for (k, v) in extra {
                attributes.insert((*k).into(), (*v).into());
            }
            SpanFact::from_raw(&RawSpan {
                trace_id: "t1".into(),
                span_id: name.into(),
                parent_span_id: String::new(),
                span_name: name.into(),
                service_name: "claude-code".into(),
                start_unix_nano: 1,
                end_unix_nano: 2,
                attributes,
                events: vec![],
            })
        };
        let call = cc(
            "claude_code.llm_request",
            &[
                (gen_ai::REQUEST_MODEL, "claude-haiku-5-5"),
                (local::INPUT_TOKENS, "164"),
                (local::OUTPUT_TOKENS, "2"),
                (local::CACHE_READ_TOKENS, "11382"),
            ],
        );
        assert!(call.is_model_call);
        assert_eq!(call.thread_id.as_deref(), Some("sess-1"));
        assert_eq!(call.model.as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(
            (call.input_tokens, call.output_tokens, call.cached_tokens),
            (Some(164), Some(2), Some(11382))
        );
        let agent = cc(
            "claude_code.interaction",
            &[(gen_ai::OPERATION_NAME, "invoke_agent")],
        );
        let tool = cc(
            "claude_code.tool",
            &[(gen_ai::OPERATION_NAME, "execute_tool")],
        );
        let wait = cc("claude_code.tool.blocked_on_user", &[]);
        assert!(!agent.is_model_call && !tool.is_model_call && !wait.is_model_call);
    }

    fn span(cost: &str) -> RawSpan {
        let mut attributes = BTreeMap::new();
        attributes.insert(verdict::THREAD_ID.into(), "thr_1".into());
        attributes.insert(verdict::IDEMPOTENCY_KEY.into(), "k".into());
        attributes.insert(verdict::COST_USD.into(), cost.into());
        RawSpan {
            trace_id: "t1".into(),
            span_id: "s1".into(),
            parent_span_id: String::new(),
            span_name: "chat claude-opus-5.5".into(),
            service_name: "adam".into(),
            start_unix_nano: 1_793_300_000_000_000_001,
            end_unix_nano: 1_793_300_000_000_000_002,
            attributes,
            events: vec![],
        }
    }

    fn event(key: Option<&str>, time: i64) -> RawEvent {
        let mut attributes = BTreeMap::new();
        if let Some(k) = key {
            attributes.insert(verdict::IDEMPOTENCY_KEY.into(), k.into());
        }
        RawEvent {
            trace_id: "t".into(),
            span_id: "s".into(),
            event_name: "exception".into(),
            time_unix_nano: time,
            attributes,
        }
    }

    #[test]
    fn one_nanosecond_changes_the_hash() {
        let a = span("0.42");
        let mut b = a.clone();
        b.start_unix_nano += 1;
        assert_ne!(span_payload_hash(&a), span_payload_hash(&b));
        assert_ne!(span_payload_hash(&a), span_payload_hash(&span("0.99")));
    }

    #[test]
    fn hash_parts_are_unambiguous() {
        assert_ne!(sha256_hex(&[b"a\0b", b""]), sha256_hex(&[b"a", b"b\0"]));
        assert_ne!(sha256_hex(&[b"ab", b"c"]), sha256_hex(&[b"a", b"bc"]));
    }

    #[test]
    fn model_call_extracts_typed_columns_and_keeps_the_payload() {
        let f = SpanFact::from_raw(&span("0.42"));
        assert!(f.is_model_call);
        assert_eq!(f.model.as_deref(), Some("claude-opus-5.5"));
        assert_eq!(f.idempotency_key.as_deref(), Some("k"));
        assert_eq!(f.cost_usd, Some(0.42));
        assert_eq!(f.payload["attributes"][verdict::COST_USD], "0.42");
        assert_eq!(f.payload["start_unix_nano"], "1793300000000000001");
    }

    #[test]
    fn non_finite_numbers_are_not_extracted() {
        assert_eq!(SpanFact::from_raw(&span("NaN")).cost_usd, None);
        assert_eq!(SpanFact::from_raw(&span("inf")).cost_usd, None);
    }

    #[test]
    fn event_ids_follow_the_key_or_else_the_time() {
        // Keyed: the same key is the same event, whatever its time.
        assert_eq!(
            stable_event_id(&event(Some("k1"), 1)),
            stable_event_id(&event(Some("k1"), 2))
        );
        assert_ne!(
            stable_event_id(&event(Some("k1"), 1)),
            stable_event_id(&event(Some("k2"), 1))
        );
        // Keyless: two same-named events at different times stay two events.
        assert_ne!(
            stable_event_id(&event(None, 1)),
            stable_event_id(&event(None, 2))
        );
        assert_eq!(
            stable_event_id(&event(None, 1)),
            stable_event_id(&event(None, 1))
        );
    }
}
