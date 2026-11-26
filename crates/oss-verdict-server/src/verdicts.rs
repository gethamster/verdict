//! `/v1/verdicts` — issue a Verdict (evaluator role), read one back, and list
//! the verdicts that weighed a decision. A verdict judges one artifact in one
//! environment, and is read back by both. The
//! server computes each obligation's state from the admissible Evidence via the
//! frozen schema rules, sets the decision via the gate, and persists the header
//! and per-obligation rows in one transaction. A verdict issued here weighs
//! every piece of evidence stored for the artifact; one recorded with its run
//! ([`crate::runs`]) weighs that run's evidence only, by the same rules.

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{
    extract::{Path, Query, State},
    Extension, Json,
};
use oss_verdict_schema::obligation::{decision_ref_problem, Obligation};
use oss_verdict_schema::verdict::{
    compose, environment_id_problem, obligation_state, Decision, EvidenceView, ObligationOutcome,
    Observation, EVALUATOR_VERSION,
};
use oss_verdict_store::{
    ContractKey, DecisionFilter, EvidenceFilter, NewEvidence, NewVerdict, StoredVerdict,
    VerdictObligationRow,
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

fn next_action_of(d: Decision) -> Option<String> {
    match d {
        Decision::Accept => None,
        Decision::Reject => Some("repair_or_reject".into()),
        Decision::GatherEvidence => Some("collect_missing_observation".into()),
        Decision::NeedsClarification => Some("clarify_intent".into()),
        Decision::Blocked => Some("unblock_environment".into()),
    }
}

/// The frozen contract a verdict for `environment_id` judges, with its
/// obligations, or why there is nothing to judge.
pub(crate) async fn contract_to_judge(
    st: &AppState,
    key: &ContractKey,
    environment_id: &str,
    rid: &str,
) -> Result<(i64, Vec<Obligation>), ApiError> {
    if !(1..=crate::contracts::MAX_VERSION).contains(&key.version) {
        return Err(ApiError::bad_request(
            format!(
                "version must be from 1 to {}",
                crate::contracts::MAX_VERSION
            ),
            rid,
        ));
    }
    if let Some(problem) = environment_id_problem(environment_id) {
        return Err(ApiError::bad_request(
            format!("environment_id {problem}"),
            rid,
        ));
    }
    let contract = st
        .store
        .get_contract(key)
        .await
        .map_err(|e| ApiError::from_store(e, rid))?
        .ok_or_else(|| ApiError::not_found("contract not found", rid))?;
    let obligations: Vec<Obligation> = serde_json::from_value(contract.obligations)
        .map_err(|e| ApiError::corrupt("stored obligations", e, rid))?;
    // With no mandatory obligation the gate has nothing to judge, and an accept
    // would carry no evidence at all.
    if !obligations.iter().any(|o| o.mandatory) {
        return Err(ApiError::bad_request(
            "contract has no mandatory obligations to judge",
            rid,
        ));
    }
    Ok((contract.id, obligations))
}

/// What weighing evidence against a contract's obligations gives.
pub(crate) struct Weighed {
    pub decision: Decision,
    /// One row per obligation, in the contract's order, citing no evidence
    /// yet.
    pub rows: Vec<VerdictObligationRow>,
    /// For each row, the positions in the evidence given of the fresh
    /// evidence it weighed.
    pub cited: Vec<Vec<usize>>,
}

/// Compute each obligation's state from `evidence`, all of it for the
/// artifact under evaluation, and the decision from the states, by the frozen
/// schema rules.
pub(crate) fn weigh(
    obligations: &[Obligation],
    evidence: &[&NewEvidence],
    environment_id: &str,
    rid: &str,
) -> Result<Weighed, ApiError> {
    let mut outcomes = Vec::with_capacity(obligations.len());
    let mut rows = Vec::with_capacity(obligations.len());
    let mut cited = Vec::with_capacity(obligations.len());
    for o in obligations {
        // Only evidence from the producer the obligation actually requires is
        // weighed: a fresh view counts toward this obligation only
        // when it came from `evidence_requirement.producer`. Evidence sharing
        // the obligation id but from another (or an unnamed) producer is not the
        // required observation, so absent the required producer the obligation
        // stays unknown rather than being flipped by unrelated rows.
        let want = o.evidence_requirement.producer.as_str();
        let mine: Vec<(usize, &NewEvidence)> = evidence
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, e)| e.obligation_id == o.id)
            .filter(|(_, e)| {
                e.procedure_id.as_deref() == Some(want)
                    || e.producer_identity.as_deref() == Some(want)
            })
            .collect();
        let views = mine
            .iter()
            .map(|(_, e)| {
                let obs = &e.observation;
                // Validated on write, so an unreadable result is stored-data damage.
                let result = Observation::deserialize(&obs["result"])
                    .map_err(|e| ApiError::corrupt("evidence observation", e, rid))?;
                Ok(EvidenceView {
                    // Fresh: the producer reported an artifact match and the
                    // environment is the evaluated one. Evidence without an
                    // environment_id is never fresh.
                    fresh: e.artifact_match && e.environment_id.as_deref() == Some(environment_id),
                    result,
                    complete: e.collection_status == "complete",
                    confidence: obs.get("confidence").and_then(|v| v.as_f64()),
                })
            })
            .collect::<Result<Vec<EvidenceView>, ApiError>>()?;
        let state = obligation_state(o, &views);

        // Record the evidence actually weighed (the fresh views).
        let fresh: Vec<usize> = mine
            .iter()
            .zip(views.iter())
            .filter(|(_, v)| v.fresh)
            .map(|((at, _), _)| *at)
            .collect();

        outcomes.push(ObligationOutcome {
            mandatory: o.mandatory,
            state,
        });
        rows.push(VerdictObligationRow {
            obligation_id: o.id.clone(),
            state: state.as_str().to_string(),
            evidence_ids: Vec::new(),
            reason: Some(format!("{} fresh view(s) weighed", fresh.len())),
        });
        cited.push(fresh);
    }
    Ok(Weighed {
        decision: compose(&outcomes),
        rows,
        cited,
    })
}

/// The verdict to store for `decision` and its `rows`.
pub(crate) fn new_verdict(
    req: IssueVerdictRequest,
    contract_id: i64,
    decision: Decision,
    rows: Vec<VerdictObligationRow>,
) -> NewVerdict {
    let accepted_scope = match decision {
        Decision::Accept => Some(serde_json::json!({
            "artifact_digest": req.artifact_digest,
            "environment_id": req.environment_id,
            "coverage": "all mandatory obligations supported",
        })),
        _ => None,
    };
    NewVerdict {
        contract_id,
        contract_version: req.version as i32,
        artifact_digest: req.artifact_digest,
        environment_id: req.environment_id,
        evaluator_version: EVALUATOR_VERSION.to_string(),
        decision: decision.as_str().to_string(),
        accepted_scope,
        limitations: req.limitations,
        next_action: next_action_of(decision),
        runner_id: req.runner_id,
        tenant_id: req.tenant,
        principal_issuer: req.principal_issuer,
        principal_subject: req.principal_subject,
        obligations: rows,
    }
}

pub async fn issue(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    body: Result<Json<IssueVerdictRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<StoredVerdict>, ApiError> {
    let req = ApiError::body(body, &rid.0)?;
    let key = ContractKey {
        tenant: req.tenant.clone(),
        project: req.project.clone(),
        thread: req.thread.clone(),
        version: req.version,
    };
    let (contract_id, obligations) =
        contract_to_judge(&st, &key, &req.environment_id, &rid.0).await?;

    // Only evidence bound to this exact artifact is admissible to this verdict
    //; the store filter enforces the artifact binding.
    let evidence = st
        .store
        .query_evidence(&EvidenceFilter {
            tenant_id: req.tenant.clone(),
            contract_id,
            obligation_id: None,
            artifact_digest: Some(req.artifact_digest.clone()),
        })
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    let given: Vec<&NewEvidence> = evidence.iter().map(|e| &e.evidence).collect();
    let Weighed {
        decision,
        mut rows,
        cited,
    } = weigh(&obligations, &given, &req.environment_id, &rid.0)?;
    for (row, cited) in rows.iter_mut().zip(cited) {
        row.evidence_ids = cited.into_iter().map(|at| evidence[at].id).collect();
    }

    let verdict = st
        .store
        .insert_verdict(new_verdict(req, contract_id, decision, rows))
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(verdict))
}

pub async fn get(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Path((tenant, project, thread, version, artifact_digest, environment_id)): Path<(
        String,
        String,
        String,
        u32,
        String,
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
        .get_verdict(&key, &artifact_digest, &environment_id, EVALUATOR_VERSION)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?
    {
        Some(v) => Ok(Json(v)),
        None => Err(ApiError::not_found("verdict not found", &rid.0)),
    }
}

/// The stored verdict, its frozen contract and exactly the evidence it cites.
/// This read contains no delivery or merge decision; consumers decide how to present it.
#[derive(Debug, Serialize)]
pub struct VerdictReport {
    pub verdict: StoredVerdict,
    pub contract: oss_verdict_store::StoredContract,
    pub evidence: Vec<oss_verdict_store::StoredEvidence>,
}

pub async fn report(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Path((tenant, project, thread, version, artifact_digest, environment_id)): Path<(
        String,
        String,
        String,
        u32,
        String,
        String,
    )>,
) -> Result<Json<VerdictReport>, ApiError> {
    let key = ContractKey {
        tenant: tenant.clone(),
        project,
        thread,
        version,
    };
    let verdict = st
        .store
        .get_verdict(&key, &artifact_digest, &environment_id, EVALUATOR_VERSION)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?
        .ok_or_else(|| ApiError::not_found("verdict not found", &rid.0))?;
    Ok(Json(assemble_report(&st, &rid.0, &tenant, verdict).await?))
}

pub(crate) async fn assemble_report(
    st: &AppState,
    rid: &str,
    tenant: &str,
    verdict: StoredVerdict,
) -> Result<VerdictReport, ApiError> {
    let contract = st
        .store
        .get_contract_by_id(&tenant, verdict.verdict.contract_id)
        .await
        .map_err(|e| ApiError::from_store(e, rid))?
        .ok_or_else(|| ApiError::corrupt("verdict contract", "missing contract", rid))?;
    let all = st
        .store
        .query_evidence(&EvidenceFilter {
            tenant_id: tenant.to_owned(),
            contract_id: verdict.verdict.contract_id,
            obligation_id: None,
            artifact_digest: Some(verdict.verdict.artifact_digest.clone()),
        })
        .await
        .map_err(|e| ApiError::from_store(e, rid))?;
    let ids: std::collections::BTreeSet<i64> = verdict
        .verdict
        .obligations
        .iter()
        .flat_map(|row| row.evidence_ids.iter().copied())
        .collect();
    let evidence: Vec<_> = all.into_iter().filter(|e| ids.contains(&e.id)).collect();
    if evidence.len() != ids.len() {
        return Err(ApiError::corrupt(
            "verdict evidence",
            "cited evidence is missing",
            rid,
        ));
    }
    Ok(VerdictReport {
        verdict,
        contract,
        evidence,
    })
}

/// Query for `GET /v1/verdicts`. Taken as plain strings so every problem,
/// including an unknown parameter, is reported as this service's own 400.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionQuery {
    pub tenant: Option<String>,
    pub decision_ref: Option<String>,
    pub before: Option<String>,
    pub limit: Option<String>,
}

/// Page size when `limit` is not given.
const DEFAULT_LIMIT: u32 = 100;
/// Largest page; later pages are reached with `before`.
const MAX_LIMIT: u32 = 1000;

/// One verdict that weighed a decision: the record exactly as stored, and
/// the ids of its contract's obligations that cite the decision.
#[derive(Debug, Serialize)]
pub struct DecisionVerdict {
    pub obligation_ids: Vec<String>,
    pub verdict: StoredVerdict,
}

/// A positive whole number written as plain digits, or `None`.
fn digits<T: std::str::FromStr>(s: &str) -> Option<T> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

/// `GET /v1/verdicts?tenant=T&decision_ref=D[&limit=N][&before=ID]`: the
/// verdicts in organization T whose contract has an obligation citing D,
/// newest first. To page, pass the smallest id of a page as `before`.
pub async fn by_decision(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    query: Result<Query<DecisionQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Vec<DecisionVerdict>>, ApiError> {
    let bad = |m: &str| ApiError::bad_request(m, &rid.0);
    let Query(q) = query.map_err(|e| bad(&e.body_text()))?;
    let tenant = q
        .tenant
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| bad("`tenant` is required"))?;
    let decision_ref = q
        .decision_ref
        .filter(|d| !d.trim().is_empty())
        .ok_or_else(|| bad("`decision_ref` is required"))?;
    if let Some(problem) = decision_ref_problem(&decision_ref) {
        return Err(bad(&format!("`decision_ref` {problem}")));
    }
    let limit = match q.limit.as_deref() {
        None => DEFAULT_LIMIT,
        Some(l) => digits::<u32>(l)
            .filter(|n| (1..=MAX_LIMIT).contains(n))
            .ok_or_else(|| {
                bad(&format!(
                    "`limit` must be a whole number from 1 to {MAX_LIMIT}"
                ))
            })?,
    };
    let before = match q.before.as_deref() {
        None => None,
        Some(b) => Some(
            digits::<i64>(b)
                .filter(|n| *n > 0)
                .ok_or_else(|| bad("`before` must be a verdict id (a positive whole number)"))?,
        ),
    };
    let verdicts = st
        .store
        .verdicts_for_decision(&DecisionFilter {
            tenant_id: tenant.clone(),
            decision_ref: decision_ref.clone(),
            before,
            limit,
        })
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    // Each contract is read once, however many of its verdicts are listed.
    let mut cited: std::collections::HashMap<i64, Vec<String>> = Default::default();
    let mut out = Vec::with_capacity(verdicts.len());
    for verdict in verdicts {
        let id = verdict.verdict.contract_id;
        let obligation_ids = match cited.get(&id) {
            Some(ids) => ids.clone(),
            None => {
                let ids = st
                    .store
                    .get_contract_by_id(&tenant, id)
                    .await
                    .map_err(|e| ApiError::from_store(e, &rid.0))?
                    .map(|c| c.obligations_citing(&decision_ref))
                    .unwrap_or_default();
                cited.insert(id, ids.clone());
                ids
            }
        };
        // The store listed it as citing the decision; if its contract is
        // gone or cites nothing, the store and this check disagree.
        if obligation_ids.is_empty() {
            let detail = format!(
                "verdict {} in {tenant}: contract {id} is missing or cites no obligation for the decision",
                verdict.id
            );
            return Err(ApiError::corrupt("decision lookup", detail, &rid.0));
        }
        out.push(DecisionVerdict {
            obligation_ids,
            verdict,
        });
    }
    Ok(Json(out))
}
