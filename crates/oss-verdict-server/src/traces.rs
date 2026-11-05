//! What the traces say: a thread's summary, and how far ingestion has got.

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use oss_verdict_store::{FactStore, ThreadSummary};
use serde_json::{json, Value};
use std::sync::Arc;

/// The checkpoint the server's ClickHouse feed keeps.
pub const SOURCE: &str = "clickhouse.otel_traces";

fn facts(st: &AppState, rid: &str) -> Result<Arc<dyn FactStore>, ApiError> {
    st.facts.clone().ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "traces_not_kept",
            "this service keeps no traces: run it on Postgres, and set \
             OSS_VERDICT_CLICKHOUSE_URL to read them",
            rid,
        )
    })
}

/// `GET /v1/traces/threads/{thread_id}`: what the traces say about a
/// `supabuild.thread.id`. A thread with no spans is a 404.
pub async fn thread(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Path(thread_id): Path<String>,
) -> Result<Json<ThreadSummary>, ApiError> {
    let s = facts(&st, &rid.0)?
        .thread_summary(&thread_id)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    if s.spans == 0 && s.events.is_empty() {
        return Err(ApiError::not_found(
            format!("no spans or events for thread {thread_id}"),
            &rid.0,
        ));
    }
    Ok(Json(s))
}

/// `GET /v1/traces/status`: how far the ClickHouse feed has read, and what it
/// quarantined.
pub async fn status(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
) -> Result<Json<Value>, ApiError> {
    let f = facts(&st, &rid.0)?;
    let err = |e| ApiError::from_store(e, &rid.0);
    let cp = f.get_checkpoint(SOURCE).await.map_err(err)?;
    Ok(Json(json!({
        "source": SOURCE,
        "watermark_unix_nano": cp.watermark_unix_nano,
        "overlap_nanos": cp.overlap_nanos,
        "spans_seen": cp.spans_seen,
        "events_seen": cp.events_seen,
        "conflicts_seen": cp.conflicts_seen,
        "spans_stored": f.span_count().await.map_err(err)?,
        "model_calls": f.model_call_count().await.map_err(err)?,
        "span_conflicts": f.span_conflicts().await.map_err(err)?.len(),
        "event_conflicts": f.event_conflicts().await.map_err(err)?.len(),
    })))
}
