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

/// Failures in a row after which even an outage is logged as an error.
pub const ALARM_AFTER_FAILURES: u32 = 6;

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct FeedHealth {
    /// How often the loop polls, in seconds.
    pub poll_secs: u64,
    /// How long reading may go without progress before it counts as
    /// stalled: three poll intervals, or a poll that runs out of time and
    /// the interval after it, whichever is longer.
    pub stall_after_secs: u64,
    /// When reading started, in Unix seconds.
    pub started_unix: i64,
    /// When a poll last read everything there was, in Unix seconds.
    pub last_ok_unix: Option<i64>,
    /// When reading last made progress, in Unix seconds: a poll read
    /// everything there was, or moved the watermark forward. Reading the
    /// overlap again is not progress.
    pub last_progress_unix: Option<i64>,
    /// The last poll ran out of time part way through a backlog, after
    /// moving the watermark forward; the next poll carries on.
    pub catching_up: bool,
    /// Polls that ran out of time while catching up, since a poll last read
    /// everything there was. A failed poll does not end a catch-up: the
    /// backlog is still there, so it neither adds to the count nor resets
    /// it.
    pub catching_up_polls: u32,
    /// The last poll's error, until a poll succeeds or makes progress.
    pub last_error: Option<String>,
    pub consecutive_failures: u32,
    /// Rows, spans and events not stored because they cannot be, counted
    /// since this process started.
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
    /// A loop that polls every `poll_secs` seconds, gives a poll up to
    /// `deadline_secs`, and started at `started_unix`.
    pub fn new(poll_secs: u64, deadline_secs: u64, started_unix: i64) -> Self {
        Self {
            poll_secs,
            stall_after_secs: poll_secs
                .saturating_mul(3)
                .max(deadline_secs.saturating_add(poll_secs)),
            started_unix,
            ..Self::default()
        }
    }

    /// Record one poll, which ended at `now_unix` as `polled`, and the rows,
    /// spans and events it did not store.
    pub fn record(&mut self, report: &PollReport, polled: &Polled, now_unix: i64) {
        self.rejected += report.rejected.len() as i64;
        match polled {
            Polled::Finished => {
                self.last_ok_unix = Some(now_unix);
                self.last_progress_unix = Some(now_unix);
                self.catching_up = false;
                self.catching_up_polls = 0;
                self.last_error = None;
                self.consecutive_failures = 0;
            }
            Polled::CutShort => {
                self.last_progress_unix = Some(now_unix);
                self.catching_up = true;
                self.catching_up_polls += 1;
                self.last_error = None;
                self.consecutive_failures = 0;
            }
            Polled::Failed {
                failure,
                progressed,
            } => {
                if *progressed {
                    self.last_progress_unix = Some(now_unix);
                }
                self.last_error = Some(failure.message.clone());
                self.consecutive_failures += 1;
            }
        }
    }

    /// Reading has run out of time catching up [`ALARM_AFTER_FAILURES`]
    /// times or more since it last reached the end: worth a warning, not
    /// just a note.
    pub fn long_catch_up(&self) -> bool {
        self.catching_up_polls >= ALARM_AFTER_FAILURES
    }

    /// Record that the reading loop has stopped, and why.
    pub fn stop(&mut self, why: String) {
        self.stopped = true;
        self.last_error = Some(why);
    }

    /// Reading has made no progress for longer than `stall_after_secs`
    /// (counted from the start, before any progress).
    pub fn stalled(&self, now_unix: i64) -> bool {
        let since = self.last_progress_unix.unwrap_or(self.started_unix);
        now_unix.saturating_sub(since) > i64::try_from(self.stall_after_secs).unwrap_or(i64::MAX)
    }

    /// How far behind reading is, in seconds: from the later of the last
    /// poll that read everything there was and the end of the last span
    /// read (`watermark_unix_nano`), to `now_unix`.
    pub fn behind_secs(&self, watermark_unix_nano: i64, now_unix: i64) -> i64 {
        let read_to = (watermark_unix_nano / 1_000_000_000).max(self.last_ok_unix.unwrap_or(0));
        now_unix.saturating_sub(read_to).max(0)
    }

    /// Why traces may be missing from the store because reading them is not
    /// working, or not done, or `None` while it works.
    pub fn trouble(&self, now_unix: i64) -> Option<&'static str> {
        if self.stopped {
            Some("has stopped reading traces")
        } else if self.last_error.is_some() {
            Some("is failing to read traces")
        } else if self.last_ok_unix.is_none() || self.catching_up {
            Some("has not caught up with the traces yet")
        } else if self.stalled(now_unix) {
            Some("has not read traces for a while")
        } else {
            None
        }
    }
}

/// How one poll ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Polled {
    /// It read everything there was.
    Finished,
    /// It ran out of time after moving the watermark forward at least once:
    /// progress through a backlog, which the next poll carries on. Not a
    /// failure.
    CutShort,
    /// It failed; `progressed` when it moved the watermark forward at least
    /// once first.
    Failed {
        failure: PollFailure,
        progressed: bool,
    },
}

/// Why a poll failed, as the reading loop reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollFailure {
    /// It looks like an outage, likely to pass on its own.
    pub unavailable: bool,
    /// Worth an error rather than a warning: it does not look like an
    /// outage, or one has lasted [`ALARM_AFTER_FAILURES`] polls.
    pub alarming: bool,
    pub message: String,
}

/// Poll `feed` once, giving up after `deadline`, and record how it went in
/// `shared`. Returns what the poll did, even if it stopped part way, and how
/// it ended.
pub async fn poll_once(
    feed: &mut TraceFeed,
    from: &dyn SpanSource,
    into: &dyn FactStore,
    now_unix_nano: i64,
    deadline: Duration,
    shared: &Feed,
) -> (PollReport, Polled) {
    // Progress is a saved page that moved the watermark forward: paging
    // through the overlap again, or saving the same place, is not.
    let advances = feed.advances();
    let polled = tokio::time::timeout(deadline, feed.poll(from, into, now_unix_nano)).await;
    let progressed = feed.advances() > advances;
    let failed = |unavailable, message| Polled::Failed {
        failure: PollFailure {
            unavailable,
            alarming: false,
            message,
        },
        progressed,
    };
    let (report, mut polled) = match polled {
        Ok(Ok(r)) => (r, Polled::Finished),
        Ok(Err(e)) => (
            feed.take_report(),
            failed(e.is_unavailable(), e.to_string()),
        ),
        Err(_) if progressed => (feed.take_report(), Polled::CutShort),
        Err(_) => (
            feed.take_report(),
            failed(
                true,
                format!(
                    "a poll took over {} seconds without moving the watermark forward, and \
                     was stopped",
                    deadline.as_secs()
                ),
            ),
        ),
    };
    let mut h = health(shared);
    h.record(&report, &polled, now_unix());
    match &mut polled {
        Polled::Failed { failure, .. } => {
            failure.alarming =
                !failure.unavailable || h.consecutive_failures >= ALARM_AFTER_FAILURES;
        }
        Polled::CutShort if h.long_catch_up() => tracing::warn!(
            "reading has been catching up for {} polls without reaching the end; \
             each ran out of time after {} seconds",
            h.catching_up_polls,
            deadline.as_secs()
        ),
        Polled::CutShort => tracing::info!(
            "a poll took over {} seconds and was stopped after moving the watermark forward; \
             the next poll carries on",
            deadline.as_secs()
        ),
        Polled::Finished => {}
    }
    (report, polled)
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
/// (`verdict.thread.id`, else `gen_ai.conversation.id`). A thread with no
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
        let now = now_unix();
        let mut v = json!(h);
        v["stalled"] = h.stalled(now).into();
        v["behind_secs"] = h.behind_secs(cp.watermark_unix_nano, now).into();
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
