use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{extract::State, Extension, Json};
use serde_json::{json, Value};

/// 200 with migration version when the store answers; 503 envelope otherwise.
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
    Ok(Json(
        json!({ "status": "ok", "store": "up", "migration_version": v }),
    ))
}
