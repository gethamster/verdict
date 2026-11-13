//! `/v1/attempts` — register an Attempt and look one up. The acting
//! principal rides in the body; with credentials, the authentication layer
//! has already set it to the caller's (see [`crate::auth`]).

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use oss_verdict_store::{AttemptWork, NewAttempt, StoredAttempt};
use serde::{Deserialize, Serialize};

/// The body of `POST /v1/attempts`: the attempt, and optionally what its
/// work was and what it took (`kind`, `cost_usd`, `duration_secs`).
#[derive(Debug, Deserialize, Serialize)]
pub struct RecordAttempt {
    #[serde(flatten)]
    pub attempt: NewAttempt,
    #[serde(flatten)]
    pub work: AttemptWork,
}

pub async fn record(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    body: Result<Json<RecordAttempt>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<StoredAttempt>, ApiError> {
    let req = ApiError::body(body, &rid.0)?;
    req.work
        .validate()
        .map_err(|m| ApiError::bad_request(m, &rid.0))?;
    let attempt = st
        .store
        .insert_attempt_with(req.attempt, req.work)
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
