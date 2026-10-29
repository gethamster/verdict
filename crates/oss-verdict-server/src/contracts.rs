//! `/v1/contracts` freeze + get. Typed stubs in the scaffold: request and
//! response types are fixed; handlers return 501 until the M1 card lands.

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use oss_verdict_store::StoredContract;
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

pub async fn freeze(
    State(_st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Json(_req): Json<FreezeRequest>,
) -> Result<Json<FreezeResponse>, ApiError> {
    Err(ApiError::not_implemented("POST /v1/contracts", &rid.0))
}

pub async fn get(
    State(_st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Path((_t, _p, _th, _v)): Path<(String, String, String, u32)>,
) -> Result<Json<StoredContract>, ApiError> {
    Err(ApiError::not_implemented("GET /v1/contracts", &rid.0))
}
