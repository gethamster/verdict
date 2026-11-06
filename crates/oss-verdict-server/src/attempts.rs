//! `/v1/attempts` — register an Attempt and look one up. The acting
//! principal rides in the body; with credentials, the authentication layer
//! has already set it to the caller's (see [`crate::auth`]).

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use oss_verdict_store::{NewAttempt, StoredAttempt};

pub async fn record(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    body: Result<Json<NewAttempt>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<StoredAttempt>, ApiError> {
    let req = ApiError::body(body, &rid.0)?;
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
