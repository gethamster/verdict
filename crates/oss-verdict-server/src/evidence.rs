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
use oss_verdict_store::{EvidenceFilter, NewArtifact, NewEvidence, StoreError, StoredEvidence};
use serde::Deserialize;

fn default_artifact_kind() -> String {
    "artifact".to_string()
}

#[derive(Debug, Deserialize)]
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
    Json(req): Json<AttachEvidenceRequest>,
) -> Result<Json<StoredEvidence>, ApiError> {
    let e = req.evidence;
    // The evaluated artifact belongs to the attempt's thread; look it up so the
    // artifact row (and the evidence FK) can be satisfied.
    let attempt = st
        .store
        .get_attempt(&e.attempt_id)
        .await
        .map_err(|err| ApiError::from_store(err, &rid.0))?
        .ok_or_else(|| ApiError::bad_request("unknown attempt_id", &rid.0))?;

    let artifact = NewArtifact {
        artifact_digest: e.artifact_digest.clone(),
        kind: req.artifact_kind,
        reference: req.artifact_ref,
        thread_id: attempt.attempt.thread_id.clone(),
        tenant_id: e.tenant_id.clone(),
        principal_issuer: e.principal_issuer.clone(),
        principal_subject: e.principal_subject.clone(),
    };
    // Register the artifact on first reference. The artifact is keyed by
    // (tenant_id, artifact_digest), so a conflict here can only be this same
    // organization re-registering the same digest (idempotent, harmless); it can
    // never mean reusing another organization's artifact row. Cross-tenant
    // binding is caught by the evidence foreign keys below, which surface as a
    // 4xx rather than being swallowed.
    match st.store.insert_artifact(artifact).await {
        Ok(_) | Err(StoreError::Conflict(_)) => {}
        Err(err) => return Err(ApiError::from_store(err, &rid.0)),
    }

    let evidence = st
        .store
        .insert_evidence(e)
        .await
        .map_err(|err| ApiError::from_store(err, &rid.0))?;
    Ok(Json(evidence))
}

#[derive(Debug, Deserialize)]
pub struct EvidenceQuery {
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
            contract_id: q.contract,
            obligation_id: q.obligation,
            artifact_digest: q.artifact,
        })
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(rows))
}
