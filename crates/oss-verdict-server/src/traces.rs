//! What the traces say: a thread's summary, and how far ingestion has got.

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use oss_verdict_store::{FactStore, PollReport, SpanSource, ThreadSummary, TraceFeed};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// The checkpoint the server's ClickHouse feed keeps.
pub const SOURCE: &str = "clickhouse.otel_traces";

/// How reading traces is going, shared by the reading loop and the routes.
pub type Feed = Arc<std::sync::Mutex<FeedHealth>>;

/// How many poll intervals may pass without a successful poll before
/// reading counts as stalled.
pub const STALLED_AFTER_POLLS: u64 = 3;

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct FeedHealth {
    /// How often the loop polls, in seconds.
    pub poll_secs: u64,
    /// When reading started, in Unix seconds.
    pub started_unix: i64,
    /// When a poll last succeeded, in Unix seconds.
    pub last_ok_unix: Option<i64>,
    /// The last poll's error, until a poll succeeds.
    pub last_error: Option<String>,
    pub consecutive_failures: u32,
    /// Rows and spans passed because they cannot be stored, counted since
    /// this process started.
    pub rejected: i64,
    /// The reading loop has stopped, and does not restart until the service
    /// does.
    pub stopped: bool,
    /// How turning trace corrections into boomerangs is going.
    pub linking: LinkHealth,
}

/// How turning trace corrections into boomerangs is going, since this
/// process started.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct LinkHealth {
    /// When a linking pass last finished, in Unix seconds.
    pub last_ok_unix: Option<i64>,
    /// The last pass's error, until a pass finishes.
    pub last_error: Option<String>,
    /// Boomerangs recorded from trace corrections.
    pub recorded: i64,
    /// Corrections that could not be linked.
    pub unlinked: i64,
}

impl LinkHealth {
    /// Record one pass, finished at `now_unix`, and why it stopped, if it did.
    pub fn record(
        &mut self,
        recorded: usize,
        unlinked: usize,
        failed: Option<String>,
        now_unix: i64,
    ) {
        self.recorded += recorded as i64;
        self.unlinked += unlinked as i64;
        match failed {
            None => {
                self.last_ok_unix = Some(now_unix);
                self.last_error = None;
            }
            Some(e) => self.last_error = Some(e),
        }
    }
}

/// Read a shared [`FeedHealth`], even if a panic poisoned its lock.
pub fn health(feed: &Feed) -> std::sync::MutexGuard<'_, FeedHealth> {
    feed.lock().unwrap_or_else(|e| e.into_inner())
}

impl FeedHealth {
    /// A loop that polls every `poll_secs` seconds, started at `started_unix`.
    pub fn new(poll_secs: u64, started_unix: i64) -> Self {
        Self {
            poll_secs,
            started_unix,
            ..Self::default()
        }
    }

    /// Record one poll, finished at `now_unix`: the rows it passed, and why
    /// it failed, if it did.
    pub fn record(&mut self, report: &PollReport, failed: Option<&PollFailure>, now_unix: i64) {
        self.rejected += report.rejected.len() as i64;
        match failed {
            None => {
                self.last_ok_unix = Some(now_unix);
                self.last_error = None;
                self.consecutive_failures = 0;
            }
            Some(f) => {
                self.last_error = Some(f.message.clone());
                self.consecutive_failures += 1;
            }
        }
    }

    /// Record that the reading loop has stopped, and why.
    pub fn stop(&mut self, why: String) {
        self.stopped = true;
        self.last_error = Some(why);
    }

    /// No poll has succeeded for [`STALLED_AFTER_POLLS`] poll intervals
    /// (counted from the start, before the first success).
    pub fn stalled(&self, now_unix: i64) -> bool {
        let since = self.last_ok_unix.unwrap_or(self.started_unix);
        let limit = STALLED_AFTER_POLLS.saturating_mul(self.poll_secs.max(1));
        now_unix.saturating_sub(since) > i64::try_from(limit).unwrap_or(i64::MAX)
    }

    /// Why traces may be missing from the store because reading them is not
    /// working, or `None` while it works.
    pub fn trouble(&self, now_unix: i64) -> Option<&'static str> {
        if self.stopped {
            Some("has stopped reading traces")
        } else if self.last_ok_unix.is_none() {
            Some("has not read traces successfully yet")
        } else if self.last_error.is_some() {
            Some("is failing to read traces")
        } else if self.stalled(now_unix) {
            Some("has not read traces for a while")
        } else {
            None
        }
    }
}

/// Why a poll failed, as the reading loop reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollFailure {
    /// It looks like an outage, likely to pass on its own.
    pub unavailable: bool,
    pub message: String,
}

/// Poll `feed` once, giving up after `deadline`, and record how it went in
/// `shared`. Returns what the poll did, even if it stopped part way, and why
/// it failed, if it did.
pub async fn poll_once(
    feed: &mut TraceFeed,
    from: &dyn SpanSource,
    into: &dyn FactStore,
    now_unix_nano: i64,
    deadline: Duration,
    shared: &Feed,
) -> (PollReport, Option<PollFailure>) {
    let polled = tokio::time::timeout(deadline, feed.poll(from, into, now_unix_nano)).await;
    let (report, failed) = match polled {
        Ok(Ok(r)) => (r, None),
        Ok(Err(e)) => (
            feed.take_report(),
            Some(PollFailure {
                unavailable: e.is_unavailable(),
                message: e.to_string(),
            }),
        ),
        Err(_) => (
            feed.take_report(),
            Some(PollFailure {
                unavailable: true,
                message: format!(
                    "a poll took over {} seconds and was stopped",
                    deadline.as_secs()
                ),
            }),
        ),
    };
    health(shared).record(&report, failed.as_ref(), now_unix());
    (report, failed)
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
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
/// spans or events is a 404 while this service reads traces without
/// trouble, and a 503 `traces_unavailable` while its reading is not working.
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
        let trouble = st.feed.as_ref().and_then(|f| health(f).trouble(now_unix()));
        if let Some(trouble) = trouble {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "traces_unavailable",
                format!(
                    "no traces for thread {thread_id} yet, and this service {trouble}: \
                     see GET /v1/traces/status"
                ),
                &rid.0,
            ));
        }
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
    let feed = st.feed.as_ref().map(|f| health(f).clone());
    let reading = feed.as_ref().is_some_and(|h| !h.stopped);
    let feed = feed.map(|h| {
        let stalled = h.stalled(now_unix());
        let mut v = json!(h);
        v["stalled"] = stalled.into();
        v
    });
    Ok(Json(json!({
        "reading": reading,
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
