//! `/v1/evidence` — attach Evidence to an obligation (producer/collector role)
//! and look evidence up by contract/obligation/artifact. The producer records
//! observations here; it cannot write the acceptance decision (that lives only
//! on verdicts). The evaluated artifact is registered on first reference, so
//! there is no separate artifacts endpoint.

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{
    extract::{Query, State},
    Extension, Json,
};
use oss_verdict_schema::obligation::Obligation;
use oss_verdict_store::{EvidenceFilter, NewArtifact, NewEvidence, StoredEvidence};
use serde::{Deserialize, Serialize};

fn default_artifact_kind() -> String {
    "artifact".to_string()
}

#[derive(Debug, Deserialize, Serialize)]
pub struct AttachEvidenceRequest {
    #[serde(flatten)]
    pub evidence: NewEvidence,
    /// Descriptor for the evaluated artifact, used to register it on first
    /// reference (idempotent). Its digest is the evidence's `artifact_digest`.
    #[serde(default = "default_artifact_kind")]
    pub artifact_kind: String,
    #[serde(default)]
    pub artifact_ref: Option<String>,
}

pub async fn attach(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    body: Result<Json<AttachEvidenceRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<StoredEvidence>, ApiError> {
    let req = ApiError::body(body, &rid.0)?;
    let e = req.evidence;
    let bad = |m: &str| ApiError::bad_request(m, &rid.0);
    e.validate().map_err(bad)?;
    let contract = st
        .store
        .get_contract_by_id(&e.tenant_id, e.contract_id)
        .await
        .map_err(|err| ApiError::from_store(err, &rid.0))?
        .ok_or_else(|| bad("unknown contract_id"))?;
    let obligations: Vec<Obligation> = serde_json::from_value(contract.obligations)
        .map_err(|err| ApiError::corrupt("stored obligations", err, &rid.0))?;
    if !obligations.iter().any(|o| o.id == e.obligation_id) {
        return Err(bad("obligation_id is not an obligation of this contract"));
    }
    // The artifact is recorded under the attempt's thread.
    let attempt = st
        .store
        .get_attempt(&e.tenant_id, &e.attempt_id)
        .await
        .map_err(|err| ApiError::from_store(err, &rid.0))?
        .ok_or_else(|| bad("unknown attempt_id"))?;
    if attempt.attempt.contract_id != e.contract_id {
        return Err(bad("attempt_id belongs to a different contract"));
    }

    let artifact = NewArtifact {
        artifact_digest: e.artifact_digest.clone(),
        kind: req.artifact_kind,
        reference: req.artifact_ref,
        thread_id: attempt.attempt.thread_id.clone(),
        tenant_id: e.tenant_id.clone(),
        principal_issuer: e.principal_issuer.clone(),
        principal_subject: e.principal_subject.clone(),
    };
    let evidence = st
        .store
        .attach_evidence(artifact, e)
        .await
        .map_err(|err| ApiError::from_store(err, &rid.0))?;
    Ok(Json(evidence))
}

#[derive(Debug, Deserialize)]
pub struct EvidenceQuery {
    pub tenant: String,
    pub contract: i64,
    pub obligation: Option<String>,
    pub artifact: Option<String>,
}

pub async fn list(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Query(q): Query<EvidenceQuery>,
) -> Result<Json<Vec<StoredEvidence>>, ApiError> {
    let rows = st
        .store
        .query_evidence(&EvidenceFilter {
            tenant_id: q.tenant,
            contract_id: q.contract,
            obligation_id: q.obligation,
            artifact_digest: q.artifact,
        })
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(rows))
}

#[derive(Debug, Deserialize)]
pub struct LatestQuery {
    pub tenant: String,
    pub contract: i64,
    pub environment: Option<String>,
}

/// `GET /v1/evidence/latest?tenant=T&contract=ID`: the latest piece of
/// evidence each check (`procedure_id`) produced for the contract, for any
/// files in any environment, ordered by id. At most one piece per check,
/// however many runs recorded evidence. With `&environment=E`, the latest
/// each check produced in that environment: what a run looks at to reuse a
/// check's pass.
pub async fn latest(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Query(q): Query<LatestQuery>,
) -> Result<Json<Vec<StoredEvidence>>, ApiError> {
    let rows = st
        .store
        .latest_evidence_per_procedure(&q.tenant, q.contract, q.environment.as_deref())
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(rows))
}
