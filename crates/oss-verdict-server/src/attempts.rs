//! `/v1/attempts` — register an Attempt (harness §7.1) and look one up. The
//! acting principal rides in the body and is stored verbatim, not verified.

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use oss_verdict_store::{NewAttempt, StoredAttempt};

pub async fn record(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Json(req): Json<NewAttempt>,
) -> Result<Json<StoredAttempt>, ApiError> {
    let attempt = st
        .store
        .insert_attempt(req)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(attempt))
}

pub async fn get(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Path((tenant, id)): Path<(String, String)>,
) -> Result<Json<StoredAttempt>, ApiError> {
    match st
        .store
        .get_attempt(&tenant, &id)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?
    {
        Some(a) => Ok(Json(a)),
        None => Err(ApiError::not_found("attempt not found", &rid.0)),
    }
}
