//! `/v1/verdicts` — issue a Verdict (evaluator role) and read one back. The
//! server computes each obligation's state from the admissible Evidence via the
//! frozen schema rules, sets the decision via the gate, and persists the header
//! and per-obligation rows in one transaction.

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use oss_verdict_schema::obligation::Obligation;
use oss_verdict_schema::verdict::{
    compose, obligation_state, Decision, EvidenceView, ObligationOutcome, ObligationState,
    Observation, EVALUATOR_VERSION,
};
use oss_verdict_store::{
    ContractKey, EvidenceFilter, NewVerdict, StoredEvidence, StoredVerdict, VerdictObligationRow,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub struct IssueVerdictRequest {
    pub tenant: String,
    pub project: String,
    pub thread: String,
    pub version: u32,
    /// The exact artifact under evaluation; the Verdict binds to it.
    pub artifact_digest: String,
    /// The evaluated environment; evidence from another environment is stale.
    pub environment_id: String,
    pub runner_id: String,
    pub principal_issuer: String,
    pub principal_subject: String,
    #[serde(default)]
    pub limitations: Vec<String>,
}

fn observation_of(row: &StoredEvidence) -> Observation {
    match row
        .evidence
        .observation
        .get("result")
        .and_then(|v| v.as_str())
    {
        Some("pass") => Observation::Pass,
        Some("fail") => Observation::Fail,
        Some("skip") => Observation::Skip,
        // Missing or unrecognised result is a could-not-observe outcome.
        _ => Observation::Error,
    }
}

fn state_str(s: ObligationState) -> &'static str {
    match s {
        ObligationState::Supported => "supported",
        ObligationState::Contradicted => "contradicted",
        ObligationState::Unknown => "unknown",
        ObligationState::Inconclusive => "inconclusive",
    }
}

fn decision_str(d: Decision) -> &'static str {
    match d {
        Decision::Accept => "accept",
        Decision::Reject => "reject",
        Decision::GatherEvidence => "gather_evidence",
        Decision::NeedsClarification => "needs_clarification",
        Decision::Blocked => "blocked",
    }
}

fn next_action_of(d: Decision) -> Option<String> {
    match d {
        Decision::Accept => None,
        Decision::Reject => Some("repair_or_reject".into()),
        Decision::GatherEvidence => Some("collect_missing_observation".into()),
        Decision::NeedsClarification => Some("clarify_intent".into()),
        Decision::Blocked => Some("unblock_environment".into()),
    }
}

pub async fn issue(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Json(req): Json<IssueVerdictRequest>,
) -> Result<Json<StoredVerdict>, ApiError> {
    let key = ContractKey {
        tenant: req.tenant.clone(),
        project: req.project.clone(),
        thread: req.thread.clone(),
        version: req.version,
    };
    let contract = st
        .store
        .get_contract(&key)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?
        .ok_or_else(|| ApiError::not_found("contract not found", &rid.0))?;

    let obligations: Vec<Obligation> = serde_json::from_value(contract.obligations)
        .map_err(|e| ApiError::corrupt("stored obligations", e, &rid.0))?;

    // Only evidence bound to this exact artifact is admissible to this verdict
    // (invariant §18.2); the store filter enforces the artifact binding.
    let evidence = st
        .store
        .query_evidence(&EvidenceFilter {
            tenant_id: req.tenant.clone(),
            contract_id: contract.id,
            obligation_id: None,
            artifact_digest: Some(req.artifact_digest.clone()),
        })
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;

    let mut outcomes = Vec::with_capacity(obligations.len());
    let mut rows = Vec::with_capacity(obligations.len());
    for o in &obligations {
        // Only evidence from the producer the obligation actually requires is
        // weighed (plan §2.2): a fresh view counts toward this obligation only
        // when it came from `evidence_requirement.producer`. Evidence sharing
        // the obligation id but from another (or an unnamed) producer is not the
        // required observation, so absent the required producer the obligation
        // stays unknown rather than being flipped by unrelated rows.
        let want = o.evidence_requirement.producer.as_str();
        let mine: Vec<&StoredEvidence> = evidence
            .iter()
            .filter(|r| r.evidence.obligation_id == o.id)
            .filter(|r| {
                r.evidence.procedure_id.as_deref() == Some(want)
                    || r.evidence.producer_identity.as_deref() == Some(want)
            })
            .collect();
        let views: Vec<EvidenceView> = mine
            .iter()
            .map(|r| EvidenceView {
                // Fresh means artifact and environment match the evaluated ones.
                fresh: r.evidence.artifact_match
                    && r.evidence.environment_id.as_deref() == Some(req.environment_id.as_str()),
                result: observation_of(r),
                complete: r.evidence.collection_status == "complete",
                confidence: r
                    .evidence
                    .observation
                    .get("confidence")
                    .and_then(|v| v.as_f64()),
            })
            .collect();
        let state = obligation_state(o, &views);

        // Record the evidence actually weighed (the fresh views).
        let evidence_ids: Vec<i64> = mine
            .iter()
            .zip(views.iter())
            .filter(|(_, v)| v.fresh)
            .map(|(r, _)| r.id)
            .collect();

        outcomes.push(ObligationOutcome {
            mandatory: o.mandatory,
            state,
        });
        rows.push(VerdictObligationRow {
            obligation_id: o.id.clone(),
            state: state_str(state).to_string(),
            evidence_ids,
            reason: Some(format!(
                "{} fresh view(s) weighed",
                views.iter().filter(|v| v.fresh).count()
            )),
        });
    }

    let decision = compose(&outcomes);
    let accepted_scope = match decision {
        Decision::Accept => Some(serde_json::json!({
            "artifact_digest": req.artifact_digest,
            "environment_id": req.environment_id,
            "coverage": "all mandatory obligations supported",
        })),
        _ => None,
    };

    let verdict = st
        .store
        .insert_verdict(NewVerdict {
            contract_id: contract.id,
            contract_version: req.version as i32,
            artifact_digest: req.artifact_digest,
            evaluator_version: EVALUATOR_VERSION.to_string(),
            decision: decision_str(decision).to_string(),
            accepted_scope,
            limitations: req.limitations,
            next_action: next_action_of(decision),
            runner_id: req.runner_id,
            tenant_id: req.tenant,
            principal_issuer: req.principal_issuer,
            principal_subject: req.principal_subject,
            obligations: rows,
        })
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(verdict))
}

pub async fn get(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Path((tenant, project, thread, version, artifact_digest)): Path<(
        String,
        String,
        String,
        u32,
        String,
    )>,
) -> Result<Json<StoredVerdict>, ApiError> {
    let key = ContractKey {
        tenant,
        project,
        thread,
        version,
    };
    match st
        .store
        .get_verdict(&key, &artifact_digest, EVALUATOR_VERSION)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?
    {
        Some(v) => Ok(Json(v)),
        None => Err(ApiError::not_found("verdict not found", &rid.0)),
    }
}
