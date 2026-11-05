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

/// How reading traces is going, shared by the reading loop and the routes.
pub type Feed = Arc<std::sync::Mutex<FeedHealth>>;

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct FeedHealth {
    /// When a poll last finished, in Unix seconds.
    pub last_ok_unix: Option<i64>,
    /// The last poll's error, until a poll succeeds.
    pub last_error: Option<String>,
    pub consecutive_failures: u32,
    /// Rows and spans passed because they could never be stored.
    pub rejected: i64,
}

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

/// `GET /v1/traces/threads/{thread_id}`: what the traces say about a thread
/// (`supabuild.thread.id`, else `gen_ai.conversation.id`). A thread with no
/// spans or events is a 404.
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

/// `GET /v1/traces/status`: whether this service reads traces and how that is
/// going, how far it has read, and how many spans, events and conflicts it
/// has kept.
pub async fn status(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
) -> Result<Json<Value>, ApiError> {
    let f = facts(&st, &rid.0)?;
    let err = |e| ApiError::from_store(e, &rid.0);
    let cp = f.get_checkpoint(SOURCE).await.map_err(err)?;
    let feed = st.feed.as_ref().map(|f| f.lock().expect("lock").clone());
    Ok(Json(json!({
        "reading": feed.is_some(),
        "feed": feed,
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
