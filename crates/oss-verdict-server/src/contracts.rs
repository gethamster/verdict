//! `/v1/contracts` freeze + get. Freeze computes the contract digest (folding
//! in obligations), validates the obligation set, and persists it. The
//! Idempotency-Key layer turns a first successful write into 202 and a replay
//! into 200.

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use oss_verdict_schema::digest::contract_digest;
use oss_verdict_store::{ContractKey, NewContract, StoredContract};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub struct FreezeRequest {
    #[serde(flatten)]
    pub input: oss_verdict_schema::digest::ContractInput,
    pub author_model: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FreezeResponse {
    pub contract: StoredContract,
}

/// The largest contract version every store can hold (a Postgres INTEGER).
pub const MAX_VERSION: u32 = i32::MAX as u32;

pub async fn freeze(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    body: Result<Json<FreezeRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<FreezeResponse>, ApiError> {
    let req = ApiError::body(body, &rid.0)?;
    if !(1..=MAX_VERSION).contains(&req.input.version) {
        return Err(ApiError::bad_request(
            format!("version must be from 1 to {MAX_VERSION}"),
            &rid.0,
        ));
    }
    // The digest also validates the obligation set (e.g. duplicate ids), so a
    // malformed contract is a 400, never silently frozen.
    let digest = contract_digest(&req.input)
        .map_err(|e| ApiError::bad_request(format!("invalid contract: {e}"), &rid.0))?;
    let obligations = serde_json::to_value(&req.input.obligations)
        .map_err(|e| ApiError::bad_request(format!("invalid obligations: {e}"), &rid.0))?;
    let content_hashes = serde_json::to_value(&req.input.content_hashes)
        .map_err(|e| ApiError::bad_request(format!("invalid content_hashes: {e}"), &rid.0))?;
    let nc = NewContract {
        key: ContractKey {
            tenant: req.input.tenant,
            project: req.input.project,
            thread: req.input.thread,
            version: req.input.version,
        },
        digest,
        author_model: req.author_model,
        checks: req.input.checks,
        decision_refs: req.input.decision_refs,
        content_hashes,
    };
    let contract = st
        .store
        .insert_contract_with_obligations(nc, obligations)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(FreezeResponse { contract }))
}

pub async fn get(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Path((tenant, project, thread, version)): Path<(String, String, String, u32)>,
) -> Result<Json<StoredContract>, ApiError> {
    let key = ContractKey {
        tenant,
        project,
        thread,
        version,
    };
    match st
        .store
        .get_contract(&key)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?
    {
        Some(c) => Ok(Json(c)),
        None => Err(ApiError::not_found("contract not found", &rid.0)),
    }
}
