//! The trace routes: a thread's summary, ingestion status, and a clear answer
//! from a service that keeps no traces.
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_server::traces::{self, poll_once, Feed, FeedHealth, PollFailure};
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::parse_traces;
use oss_verdict_store::{
    FactStore, MemFactStore, MemStore, PageRow, PollReport, SpanPosition, SpanSource, StoreError,
    TraceFeed,
};
use serde_json::Value;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;

async fn get(app: &axum::Router, path: &str) -> (u16, Value) {
    let res = app
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status().as_u16();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn with_fixture(name: &str) -> Arc<dyn FactStore> {
    let p = format!("{}/../../fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let v: Value = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
    let facts = MemFactStore::new();
    ingest(&facts, &parse_traces(&v).unwrap()).await.unwrap();
    Arc::new(facts)
}

#[tokio::test]
async fn a_threads_traces_are_summarized() {
    let facts = with_fixture("thread_correction_day3").await;
    let app = oss_verdict_server::app_with_facts(Arc::new(MemStore::new()), Some(facts), None);

    let (code, s) = get(&app, "/v1/traces/threads/thr_correction").await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["model_calls"], 1);
    assert_eq!(s["corrections_after_acceptance"], 1);
    assert_eq!(s["checks"][0]["check_id"], "chk_health");

    let (code, s) = get(&app, "/v1/traces/threads/no-such-thread").await;
    assert_eq!(
        (code, s["error"]["code"].as_str()),
        (404, Some("not_found"))
    );

    let (code, s) = get(&app, "/v1/traces/status").await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["spans_stored"], 8);
}

#[tokio::test]
async fn a_service_without_traces_says_so() {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    for path in ["/v1/traces/threads/thr_correction", "/v1/traces/status"] {
        let (code, s) = get(&app, path).await;
        assert_eq!(
            (code, s["error"]["code"].as_str()),
            (404, Some("traces_not_kept")),
            "{path}"
        );
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// A source whose first `failures` pages fail as an outage, then serves its
/// rows.
#[derive(Default)]
struct Flaky {
    failures: AtomicU32,
    rows: Mutex<Vec<PageRow>>,
}

impl Flaky {
    /// A row that cannot be read, ending at `end`.
    fn unreadable(&self, end: i64, span_id: &str) {
        self.rows.lock().unwrap().push(PageRow {
            position: SpanPosition {
                end_unix_nano: end,
                trace_id: "t".into(),
                span_id: span_id.into(),
                content_hash: 0,
            },
            span: Err("span without TraceId or SpanId".into()),
        });
    }
}

#[async_trait::async_trait]
impl SpanSource for Flaky {
    async fn page(
        &self,
        since: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<PageRow>, StoreError> {
        let fail = self
            .failures
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok();
        if fail {
            return Err(StoreError::Unavailable("connection refused".into()));
        }
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.position.end_unix_nano >= since)
            .filter(|r| after.is_none_or(|a| r.position > *a))
            .take(limit as usize)
            .cloned()
            .collect())
    }
}

#[tokio::test]
async fn each_poll_is_recorded_in_the_feeds_health() {
    let facts = MemFactStore::new();
    let source = Flaky {
        failures: 2.into(),
        ..Default::default()
    };
    source.unreadable(1, "a");
    let health: Feed = Arc::new(Mutex::new(FeedHealth::new(10, now_unix())));
    let mut feed = TraceFeed::new(traces::SOURCE, 0, 100);
    let deadline = Duration::from_secs(5);

    for n in 1..=2 {
        let (_, failed) = poll_once(&mut feed, &source, &facts, i64::MAX, deadline, &health).await;
        assert!(failed.is_some_and(|f| f.unavailable));
        let h = traces::health(&health).clone();
        assert_eq!((h.consecutive_failures, h.last_ok_unix), (n, None));
        assert!(h.last_error.is_some());
    }
    let (r, failed) = poll_once(&mut feed, &source, &facts, i64::MAX, deadline, &health).await;
    assert_eq!((failed, r.rejected.len()), (None, 1));
    let h = traces::health(&health).clone();
    assert_eq!(
        (h.consecutive_failures, h.last_error, h.rejected),
        (0, None, 1)
    );
    assert!(h.last_ok_unix.is_some());

    // Passed rows add up across polls.
    source.unreadable(2, "b");
    poll_once(&mut feed, &source, &facts, i64::MAX, deadline, &health).await;
    assert_eq!(traces::health(&health).rejected, 2);
}

#[tokio::test]
async fn a_poll_that_takes_too_long_is_stopped_and_recorded() {
    struct Hangs;
    #[async_trait::async_trait]
    impl SpanSource for Hangs {
        async fn page(
            &self,
            _: i64,
            _: Option<&SpanPosition>,
            _: u32,
        ) -> Result<Vec<PageRow>, StoreError> {
            std::future::pending().await
        }
    }
    let health: Feed = Arc::new(Mutex::new(FeedHealth::new(10, now_unix())));
    let mut feed = TraceFeed::new(traces::SOURCE, 0, 100);
    let (_, failed) = poll_once(
        &mut feed,
        &Hangs,
        &MemFactStore::new(),
        i64::MAX,
        Duration::from_millis(50),
        &health,
    )
    .await;
    assert!(failed.is_some_and(|f| f.unavailable));
    assert_eq!(traces::health(&health).consecutive_failures, 1);
}

#[tokio::test]
async fn trouble_reading_traces_is_a_503_not_a_missing_thread() {
    let facts = with_fixture("thread_correction_day3").await;
    let now = now_unix();
    let health: Feed = Arc::new(Mutex::new(FeedHealth::new(10, now)));
    let app = oss_verdict_server::app_with_facts(
        Arc::new(MemStore::new()),
        Some(facts),
        Some(health.clone()),
    );
    let missing = || get(&app, "/v1/traces/threads/no-such-thread");
    let code = |r: (u16, Value)| (r.0, r.1["error"]["code"].as_str().map(str::to_owned));
    let unavailable = (503, Some("traces_unavailable".to_owned()));
    let not_found = (404, Some("not_found".to_owned()));
    let failure = PollFailure {
        unavailable: true,
        message: "trace source unavailable: connection refused".into(),
    };

    // Not read yet: a thread with no traces may just not have been read.
    assert_eq!(code(missing().await), unavailable);
    // A thread that has traces is shown all the same.
    assert_eq!(get(&app, "/v1/traces/threads/thr_correction").await.0, 200);

    traces::health(&health).record(&PollReport::default(), None, now);
    assert_eq!(code(missing().await), not_found);
    let (_, s) = get(&app, "/v1/traces/status").await;
    assert_eq!(
        (s["reading"].as_bool(), s["feed"]["stalled"].as_bool()),
        (Some(true), Some(false))
    );

    traces::health(&health).record(&PollReport::default(), Some(&failure), now);
    assert_eq!(code(missing().await), unavailable);

    // Succeeding again, but long ago: stalled.
    traces::health(&health).record(&PollReport::default(), None, now - 3_600);
    assert_eq!(code(missing().await), unavailable);
    let (_, s) = get(&app, "/v1/traces/status").await;
    assert_eq!(s["feed"]["stalled"].as_bool(), Some(true));

    // Stopped: no longer reading.
    traces::health(&health).record(&PollReport::default(), None, now);
    traces::health(&health).stop("trace reading stopped: panicked".into());
    assert_eq!(code(missing().await), unavailable);
    let (_, s) = get(&app, "/v1/traces/status").await;
    assert_eq!(
        (s["reading"].as_bool(), s["feed"]["stopped"].as_bool()),
        (Some(false), Some(true))
    );
}
