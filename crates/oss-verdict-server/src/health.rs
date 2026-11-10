use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{extract::State, Extension, Json};
use serde_json::{json, Value};

/// The feature a service has when it records a whole run in one request
/// (`POST /v1/runs`).
pub const RUNS: &str = "runs";

/// What this service can do that an earlier one could not, for a client to
/// check before it relies on it.
pub const FEATURES: [&str; 1] = [RUNS];

/// 200 with the migration version and [`FEATURES`] when the store answers;
/// 503 envelope otherwise.
pub async fn health(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
) -> Result<Json<Value>, ApiError> {
    st.store.ping().await.map_err(|e| {
        tracing::warn!(error = %e, "health: store ping failed");
        ApiError::store_unavailable(&rid.0)
    })?;
    let v = st
        .store
        .migration_version()
        .await
        .map_err(|_| ApiError::store_unavailable(&rid.0))?;
    Ok(Json(json!({
        "status": "ok",
        "store": "up",
        "migration_version": v,
        "features": FEATURES,
    })))
}
