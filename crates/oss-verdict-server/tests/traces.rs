//! The trace routes: a thread's summary, ingestion status, and a clear answer
//! from a service that keeps no traces.
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_server::traces::{self, poll_once, Feed, FeedHealth, PollFailure, Polled};
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::parse_traces;
use oss_verdict_store::{
    FactStore, MemFactStore, MemStore, PageRow, PollReport, SpanPosition, SpanSource, StoreError,
    TraceFeed,
};
use serde_json::Value;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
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

/// The longest a poll may take, in these tests.
const DEADLINE: Duration = Duration::from_secs(5);

fn feed_health(poll_secs: u64, started_unix: i64) -> Feed {
    Arc::new(Mutex::new(FeedHealth::new(
        poll_secs,
        DEADLINE.as_secs(),
        started_unix,
    )))
}

/// A row that cannot be read, ending at `end`.
fn unreadable(end: i64, span_id: &str) -> PageRow {
    PageRow {
        position: SpanPosition {
            end_unix_nano: end,
            trace_id: "t".into(),
            span_id: span_id.into(),
            content_hash: 0,
        },
        span: Err("span without TraceId or SpanId".into()),
    }
}

/// A source whose first `failures` pages fail, as an outage or, when
/// `permanent`, as a fault a retry will meet again; then it serves its rows.
#[derive(Default)]
struct Flaky {
    failures: AtomicU32,
    permanent: bool,
    rows: Mutex<Vec<PageRow>>,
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
        if fail && self.permanent {
            return Err(StoreError::Internal("unknown table".into()));
        }
        if fail {
            return Err(StoreError::Unavailable("connection refused".into()));
        }
        Ok(page_of(&self.rows.lock().unwrap(), since, after, limit))
    }
}

fn page_of(rows: &[PageRow], since: i64, after: Option<&SpanPosition>, limit: u32) -> Vec<PageRow> {
    rows.iter()
        .filter(|r| r.position.end_unix_nano >= since)
        .filter(|r| after.is_none_or(|a| r.position > *a))
        .take(limit as usize)
        .cloned()
        .collect()
}

fn failure(polled: &Polled) -> Option<&PollFailure> {
    match polled {
        Polled::Failed { failure, .. } => Some(failure),
        _ => None,
    }
}

#[tokio::test]
async fn each_poll_is_recorded_in_the_feeds_health() {
    let facts = MemFactStore::new();
    let source = Flaky {
        failures: 2.into(),
        ..Default::default()
    };
    source.rows.lock().unwrap().push(unreadable(1, "a"));
    let health = feed_health(10, now_unix());
    let mut feed = TraceFeed::new(traces::SOURCE, 0, 100);

    for n in 1..=2 {
        let (_, polled) = poll_once(&mut feed, &source, &facts, i64::MAX, DEADLINE, &health).await;
        assert!(failure(&polled).is_some_and(|f| f.unavailable));
        let h = traces::health(&health).clone();
        assert_eq!((h.consecutive_failures, h.last_ok_unix), (n, None));
        assert!(h.last_error.is_some());
    }
    let (r, polled) = poll_once(&mut feed, &source, &facts, i64::MAX, DEADLINE, &health).await;
    assert_eq!((polled, r.rejected.len()), (Polled::Finished, 1));
    let h = traces::health(&health).clone();
    assert_eq!(
        (h.consecutive_failures, h.last_error, h.rejected),
        (0, None, 1)
    );
    assert!(h.last_ok_unix.is_some());

    // Passed rows add up across polls.
    source.rows.lock().unwrap().push(unreadable(2, "b"));
    poll_once(&mut feed, &source, &facts, i64::MAX, DEADLINE, &health).await;
    assert_eq!(traces::health(&health).rejected, 2);
}

#[tokio::test]
async fn an_outage_is_alarming_once_it_lasts_and_a_fault_at_once() {
    let poll = |source: Flaky| async move {
        let health = feed_health(10, now_unix());
        let mut feed = TraceFeed::new(traces::SOURCE, 0, 100);
        let mut alarming = Vec::new();
        for _ in 0..traces::ALARM_AFTER_FAILURES + 1 {
            let (_, polled) = poll_once(
                &mut feed,
                &source,
                &MemFactStore::new(),
                i64::MAX,
                DEADLINE,
                &health,
            )
            .await;
            alarming.push(failure(&polled).unwrap().alarming);
        }
        alarming
    };
    let outage = poll(Flaky {
        failures: 100.into(),
        ..Default::default()
    })
    .await;
    let quiet = traces::ALARM_AFTER_FAILURES as usize - 1;
    assert!(outage[..quiet].iter().all(|a| !a), "{outage:?}");
    assert!(outage[quiet..].iter().all(|a| *a), "{outage:?}");
    let fault = poll(Flaky {
        failures: 100.into(),
        permanent: true,
        ..Default::default()
    })
    .await;
    assert!(fault.iter().all(|a| *a), "{fault:?}");
}

#[tokio::test]
async fn a_poll_that_takes_too_long_without_progress_is_a_failure() {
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
    let health = feed_health(10, now_unix());
    let mut feed = TraceFeed::new(traces::SOURCE, 0, 100);
    let (_, polled) = poll_once(
        &mut feed,
        &Hangs,
        &MemFactStore::new(),
        i64::MAX,
        Duration::from_millis(50),
        &health,
    )
    .await;
    assert!(failure(&polled).is_some_and(|f| f.unavailable));
    let h = traces::health(&health).clone();
    assert_eq!((h.consecutive_failures, h.last_progress_unix), (1, None));
}

/// Serves its first page, then fails as an outage, or never answers.
struct ThenFails {
    rows: Vec<PageRow>,
    pages: AtomicU32,
    hang: bool,
}

#[async_trait::async_trait]
impl SpanSource for ThenFails {
    async fn page(
        &self,
        since: i64,
        after: Option<&SpanPosition>,
        limit: u32,
    ) -> Result<Vec<PageRow>, StoreError> {
        if self.pages.fetch_add(1, Ordering::SeqCst) >= 1 {
            if self.hang {
                return std::future::pending().await;
            }
            return Err(StoreError::Unavailable("connection reset".into()));
        }
        Ok(page_of(&self.rows, since, after, limit))
    }
}

#[tokio::test]
async fn a_poll_that_stops_after_moving_the_watermark_forward_made_progress() {
    for hang in [false, true] {
        let source = ThenFails {
            rows: vec![unreadable(1, "a"), unreadable(2, "b")],
            pages: 0.into(),
            hang,
        };
        // Reading has been failing.
        let health = feed_health(10, now_unix());
        let earlier = Polled::Failed {
            failure: PollFailure {
                unavailable: true,
                alarming: false,
                message: "connection refused".into(),
            },
            progressed: false,
        };
        for _ in 0..3 {
            traces::health(&health).record(&PollReport::default(), &earlier, now_unix());
        }
        // Pages of one: the first page passes a row, the second fails or
        // never ends.
        let mut feed = TraceFeed::new(traces::SOURCE, 0, 1);
        let (r, polled) = poll_once(
            &mut feed,
            &source,
            &MemFactStore::new(),
            i64::MAX,
            Duration::from_millis(100),
            &health,
        )
        .await;
        assert_eq!(r.rejected.len(), 1, "hang={hang}");
        let h = traces::health(&health).clone();
        assert_eq!(h.rejected, 1, "hang={hang}");
        assert!(h.last_progress_unix.is_some(), "hang={hang}");
        if hang {
            // Out of time part way through a backlog: progress, not a
            // failure, and the failures before it are over.
            assert_eq!(polled, Polled::CutShort);
            assert_eq!((h.consecutive_failures, h.last_error), (0, None));
            assert!(h.catching_up && h.last_ok_unix.is_none());
        } else {
            assert!(failure(&polled).is_some());
            assert_eq!(h.consecutive_failures, 4);
        }
    }
}

#[tokio::test]
async fn a_poll_that_only_reads_the_overlap_again_made_no_progress() {
    // Reading has got to 10; the overlap starts at 5. The rows there were
    // read before, and the page after them never ends.
    let facts = MemFactStore::new();
    let at = oss_verdict_store::Checkpoint {
        watermark_unix_nano: 10,
        ..Default::default()
    };
    facts.set_checkpoint(traces::SOURCE, &at).await.unwrap();
    let source = ThenFails {
        rows: vec![unreadable(6, "a"), unreadable(9, "b")],
        pages: 0.into(),
        hang: true,
    };
    let health = feed_health(10, now_unix());
    let mut feed = TraceFeed::new(traces::SOURCE, 5, 1);
    let (_, polled) = poll_once(
        &mut feed,
        &source,
        &facts,
        i64::MAX,
        Duration::from_millis(100),
        &health,
    )
    .await;
    assert!(failure(&polled).is_some(), "{polled:?}");
    let h = traces::health(&health).clone();
    assert_eq!((h.consecutive_failures, h.last_progress_unix), (1, None));
    assert!(!h.catching_up);
}

#[test]
fn a_long_catch_up_is_flagged_and_ends_when_a_poll_finishes() {
    let mut h = FeedHealth::new(10, 300, 0);
    let failed = Polled::Failed {
        failure: PollFailure {
            unavailable: true,
            alarming: false,
            message: "connection reset".into(),
        },
        progressed: false,
    };
    for n in 1..=traces::ALARM_AFTER_FAILURES {
        assert!(!h.long_catch_up(), "{n}");
        h.record(&PollReport::default(), &Polled::CutShort, n.into());
        // A failure on the way neither ends the catch-up nor counts in it.
        h.record(&PollReport::default(), &failed, n.into());
        assert_eq!(h.catching_up_polls, n);
    }
    assert!(h.long_catch_up());
    h.record(&PollReport::default(), &Polled::Finished, 100);
    assert!(!h.long_catch_up() && !h.catching_up);
    assert_eq!(h.catching_up_polls, 0);
}

/// Each poll moves the watermark forward with one new row, then never
/// answers for the next page.
#[derive(Default)]
struct Advancing {
    calls: AtomicU32,
}

#[async_trait::async_trait]
impl SpanSource for Advancing {
    async fn page(
        &self,
        _: i64,
        _: Option<&SpanPosition>,
        _: u32,
    ) -> Result<Vec<PageRow>, StoreError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n % 2 == 1 {
            return std::future::pending().await;
        }
        Ok(vec![unreadable(i64::from(n) + 1, &format!("r{n}"))])
    }
}

/// What tracing writes, kept for a test to read.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logs {
    fn warnings(&self) -> Vec<String> {
        String::from_utf8_lossy(&self.0.lock().unwrap())
            .lines()
            .filter(|l| l.contains(" WARN "))
            .map(str::to_owned)
            .collect()
    }
}

#[tokio::test]
async fn a_long_catch_up_is_logged_as_a_warning() {
    let logs = Logs::default();
    let writer = logs.clone();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish(),
    );
    let facts = MemFactStore::new();
    let source = Advancing::default();
    let health = feed_health(10, now_unix());
    let mut feed = TraceFeed::new(traces::SOURCE, 0, 1);
    for n in 1..=traces::ALARM_AFTER_FAILURES {
        let (_, polled) = poll_once(
            &mut feed,
            &source,
            &facts,
            i64::MAX,
            Duration::from_millis(500),
            &health,
        )
        .await;
        assert_eq!(polled, Polled::CutShort, "{n}");
        let warned = !logs.warnings().is_empty();
        assert_eq!(warned, n >= traces::ALARM_AFTER_FAILURES, "{n}");
    }
}

#[test]
fn reading_stalls_only_after_a_poll_could_have_run_out_of_time() {
    // Polls every 10 s, each given up to 300 s: stalled after 310 s without
    // progress, counted from the start before any.
    let mut h = FeedHealth::new(10, 300, 1_000);
    assert!(!h.stalled(1_310));
    assert!(h.stalled(1_311));
    h.record(&PollReport::default(), &Polled::CutShort, 2_000);
    assert!(!h.stalled(2_310));
    assert!(h.stalled(2_311));
    // A failure that moved the watermark forward first is progress too.
    let failed = Polled::Failed {
        failure: PollFailure {
            unavailable: true,
            alarming: false,
            message: "connection reset".into(),
        },
        progressed: true,
    };
    h.record(&PollReport::default(), &failed, 3_000);
    assert!(!h.stalled(3_310));
    // With slow polls, three intervals.
    let h = FeedHealth::new(100, 30, 0);
    assert!(!h.stalled(300));
    assert!(h.stalled(301));
}

#[test]
fn how_far_behind_reading_is() {
    let mut h = FeedHealth::new(10, 300, 0);
    // Catching up: as far as the last span read.
    h.record(&PollReport::default(), &Polled::CutShort, 10_000);
    assert_eq!(h.behind_secs(7_000 * 1_000_000_000, 10_000), 3_000);
    // Read everything there was: as far as that poll, however old the spans.
    h.record(&PollReport::default(), &Polled::Finished, 10_020);
    assert_eq!(h.behind_secs(7_000 * 1_000_000_000, 10_025), 5);
}

#[tokio::test]
async fn trouble_reading_traces_is_a_503_not_a_missing_thread() {
    let facts = with_fixture("thread_correction_day3").await;
    let now = now_unix();
    let health = feed_health(10, now);
    let app = oss_verdict_server::app_with_facts(
        Arc::new(MemStore::new()),
        Some(facts),
        Some(health.clone()),
    );
    let missing = || get(&app, "/v1/traces/threads/no-such-thread");
    let code = |r: (u16, Value)| (r.0, r.1["error"]["code"].as_str().map(str::to_owned));
    let unavailable = (503, Some("traces_unavailable".to_owned()));
    let not_found = (404, Some("not_found".to_owned()));
    let failed = Polled::Failed {
        failure: PollFailure {
            unavailable: true,
            alarming: false,
            message: "trace source unavailable: connection refused".into(),
        },
        progressed: false,
    };
    let record = |polled: &Polled, at| {
        traces::health(&health).record(&PollReport::default(), polled, at);
    };

    // Not read yet: a thread with no traces may just not have been read.
    assert_eq!(code(missing().await), unavailable);
    // A thread that has traces is shown all the same.
    assert_eq!(get(&app, "/v1/traces/threads/thr_correction").await.0, 200);

    record(&Polled::Finished, now);
    assert_eq!(code(missing().await), not_found);
    let (_, s) = get(&app, "/v1/traces/status").await;
    assert_eq!(
        (s["reading"].as_bool(), s["feed"]["stalled"].as_bool()),
        (Some(true), Some(false))
    );
    assert!(s["feed"]["behind_secs"].is_i64(), "{s}");

    record(&failed, now);
    assert_eq!(code(missing().await), unavailable);

    // Catching up through a backlog, then done with it.
    record(&Polled::CutShort, now);
    assert_eq!(code(missing().await), unavailable);
    let (_, s) = get(&app, "/v1/traces/status").await;
    assert_eq!(s["feed"]["catching_up_polls"], 1, "{s}");
    record(&Polled::Finished, now);
    assert_eq!(code(missing().await), not_found);

    // Read everything, but long ago: stalled.
    record(&Polled::Finished, now - 3_600);
    assert_eq!(code(missing().await), unavailable);
    let (_, s) = get(&app, "/v1/traces/status").await;
    assert_eq!(s["feed"]["stalled"].as_bool(), Some(true));

    // Stopped: no longer reading.
    record(&Polled::Finished, now);
    traces::health(&health).stop("trace reading stopped: panicked".into());
    assert_eq!(code(missing().await), unavailable);
    let (_, s) = get(&app, "/v1/traces/status").await;
    assert_eq!(
        (s["reading"].as_bool(), s["feed"]["stopped"].as_bool()),
        (Some(false), Some(true))
    );
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// An HTTP server on a free port that answers every request with `status`.
fn answering(status: &'static str) -> u16 {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut buf = [0u8; 65536];
            let _ = s.read(&mut buf);
            let body = "Code: 516. DB::Exception: otel: Authentication failed";
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

fn server(pg: &str, clickhouse: &str, port: u16) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(env!("CARGO_BIN_EXE_oss-verdict-server"));
    c.env("OSS_VERDICT_AUTH", "none")
        .env_remove("OSS_VERDICT_CREDENTIALS")
        .env("DATABASE_URL", pg)
        .env("OSS_VERDICT_ADDR", format!("127.0.0.1:{port}"))
        .env("OSS_VERDICT_CLICKHOUSE_URL", clickhouse)
        .env("OSS_VERDICT_TRACE_POLL_SECS", "1")
        .stdout(Stdio::null())
        .kill_on_drop(true);
    c
}

#[tokio::test]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn refused_clickhouse_credentials_stop_the_service_and_an_outage_does_not() {
    let pg = std::env::var("DATABASE_URL").expect("DATABASE_URL names a Postgres database");
    for status in ["401 Unauthorized", "403 Forbidden"] {
        let ch = format!("http://127.0.0.1:{}", answering(status));
        let child = server(&pg, &ch, free_port())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
            .await
            .unwrap_or_else(|_| panic!("the service kept running on {status}"))
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{status}");
        assert!(
            err.contains("check the user and password"),
            "{status}: {err}"
        );
    }

    // ClickHouse not up yet: the service runs, and says reading is failing.
    let port = free_port();
    let _child = server(&pg, &format!("http://127.0.0.1:{}", free_port()), port)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let started = Instant::now();
    loop {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "never reported"
        );
        if let Ok(r) = reqwest::get(format!("{base}/v1/traces/status")).await {
            let s: Value = serde_json::from_str(&r.text().await.unwrap()).unwrap();
            if s["feed"]["consecutive_failures"].as_u64() >= Some(1) {
                assert_eq!(s["reading"], true, "{s}");
                assert!(s["feed"]["last_error"].is_string(), "{s}");
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
