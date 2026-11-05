//! `oss-verdict-server`: the HTTP API over a store.
//!
//! - `DATABASE_URL`: where records live, `postgres://…` or `sqlite://PATH`.
//! - `OSS_VERDICT_ADDR`: the address to listen on (default `0.0.0.0:8080`).
//! - `OSS_VERDICT_MIGRATE=0`: do not apply migrations on start.
//! - `OSS_VERDICT_CLICKHOUSE_URL`: read OTel traces from this ClickHouse HTTP
//!   endpoint (for example `http://otel:otel@localhost:8123`). Needs Postgres.
//! - `OSS_VERDICT_CLICKHOUSE_DATABASE`: the database holding `otel_traces`
//!   (default `otel`).
//! - `OSS_VERDICT_TRACE_POLL_SECS`: how often to read new spans (default 10).
//! - `OSS_VERDICT_TRACE_OVERLAP_SECS`: how far back each read starts, to catch
//!   spans that reach ClickHouse late (default 600).
//! - `OSS_VERDICT_TRACE_MAX_SPAN_SECS`: the longest span read (default 86400).

use oss_verdict_server::traces::Feed;
use oss_verdict_store::{ClickHouseOtelReader, FactStore, Store, StoreError, StoreUrl, TraceFeed};
use std::sync::Arc;
use std::time::Duration;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .json()
        .init();
    if let Err(e) = serve().await {
        eprintln!("oss-verdict-server: {e}");
        std::process::exit(1);
    }
}

const FORMS: &str = "postgres://… or sqlite://PATH";

async fn serve() -> Result<(), String> {
    let url = std::env::var("DATABASE_URL")
        .map_err(|_| format!("set DATABASE_URL to the store: {FORMS}"))?;
    let url = match StoreUrl::parse(&url) {
        Ok(StoreUrl::Memory) | Err(_) => {
            return Err(format!(
                "DATABASE_URL must name a store that keeps records: {FORMS}"
            ))
        }
        Ok(url) => url,
    };
    let traces = TraceSettings::from_env()?;
    let migrate = std::env::var("OSS_VERDICT_MIGRATE").as_deref() != Ok("0");
    let (store, facts) = url
        .open_with_facts(migrate)
        .await
        .map_err(|e| e.to_string())?;
    let mut feed = None;
    if let Some(t) = traces {
        let facts = facts.clone().ok_or_else(|| {
            "OSS_VERDICT_CLICKHOUSE_URL needs a Postgres store: traces are kept there".to_owned()
        })?;
        // A wrong address, password, database or table fails now; an outage
        // is retried by the loop.
        match t.reader.probe().await {
            Err(StoreError::Unavailable(e)) => {
                tracing::warn!(clickhouse = %t.at, "ClickHouse is not answering yet: {e}")
            }
            Err(e) => return Err(format!("cannot read traces from {}: {e}", t.at)),
            Ok(()) => {}
        }
        let health: Feed = Default::default();
        feed = Some(health.clone());
        let looping = tokio::spawn(follow(t, store.clone(), facts, health.clone()));
        tokio::spawn(async move {
            if let Err(e) = looping.await {
                tracing::error!("trace reading stopped: {e}");
                health.lock().expect("lock").last_error = Some(format!("stopped: {e}"));
            }
        });
    }
    let addr = std::env::var("OSS_VERDICT_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("cannot listen on {addr}: {}", e.kind()))?;
    tracing::info!(%addr, store = %url.redacted(), "listening");
    axum::serve(
        listener,
        oss_verdict_server::app_with_facts(store, facts, feed),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .map_err(|e| e.to_string())
}

struct TraceSettings {
    reader: ClickHouseOtelReader,
    at: String,
    poll: Duration,
    overlap_nanos: i64,
}

impl TraceSettings {
    /// `None` when traces are not configured.
    fn from_env() -> Result<Option<Self>, String> {
        let Ok(url) = std::env::var("OSS_VERDICT_CLICKHOUSE_URL") else {
            return Ok(None);
        };
        let db = std::env::var("OSS_VERDICT_CLICKHOUSE_DATABASE").unwrap_or_else(|_| "otel".into());
        if db.is_empty() || !db.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!(
                "OSS_VERDICT_CLICKHOUSE_DATABASE must be letters, digits and _: {db:?}"
            ));
        }
        let secs = |name: &str, default: u64| -> Result<u64, String> {
            match std::env::var(name) {
                Err(_) => Ok(default),
                Ok(v) => v
                    .parse()
                    .map_err(|_| format!("{name} must be a whole number of seconds: {v:?}")),
            }
        };
        let poll = secs("OSS_VERDICT_TRACE_POLL_SECS", 10)?.max(1);
        let overlap = secs("OSS_VERDICT_TRACE_OVERLAP_SECS", 600)?;
        let max_span = secs("OSS_VERDICT_TRACE_MAX_SPAN_SECS", 86_400)?;
        let reader = ClickHouseOtelReader::from_url(&url, &db)
            .map_err(|e| format!("OSS_VERDICT_CLICKHOUSE_URL: {e}"))?
            .with_max_span(nanos(max_span));
        Ok(Some(Self {
            reader,
            at: format!(
                "{}/{db}",
                oss_verdict_store::redact_url(&url).trim_end_matches('/')
            ),
            poll: Duration::from_secs(poll),
            overlap_nanos: nanos(overlap),
        }))
    }
}

fn nanos(secs: u64) -> i64 {
    i64::try_from(secs.saturating_mul(1_000_000_000)).unwrap_or(i64::MAX)
}

fn now_nanos() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// The most one poll may take before it counts as failed and starts again.
const POLL_DEADLINE: Duration = Duration::from_secs(300);

/// Read new spans into the fact store for as long as the server runs, and
/// turn new post-acceptance corrections into boomerang outcomes. A failed
/// poll is retried on the next; nothing here stops the API. How it is going
/// is kept in `health`, which `/v1/traces/status` shows.
async fn follow(t: TraceSettings, store: Arc<dyn Store>, facts: Arc<dyn FactStore>, health: Feed) {
    tracing::info!(clickhouse = %t.at, "reading traces");
    let mut feed = TraceFeed::new(oss_verdict_server::traces::SOURCE, t.overlap_nanos, 1000);
    let mut linker = oss_verdict_server::outcomes::Linker::default();
    loop {
        let polled = tokio::time::timeout(
            POLL_DEADLINE,
            feed.poll(&t.reader, facts.as_ref(), now_nanos()),
        )
        .await
        .unwrap_or_else(|_| {
            Err(StoreError::Unavailable(
                "the poll took over 5 minutes".into(),
            ))
        });
        match polled {
            Ok(r) => {
                let s = r.stats;
                if s.spans_inserted + s.events_inserted + s.spans_quarantined + s.events_quarantined
                    > 0
                {
                    tracing::info!(
                        spans = s.spans_inserted,
                        events = s.events_inserted,
                        quarantined = s.spans_quarantined + s.events_quarantined,
                        "traces read"
                    );
                }
                for x in &r.rejected {
                    tracing::error!(
                        trace_id = %x.position.trace_id,
                        span_id = %x.position.span_id,
                        end_unix_nano = x.position.end_unix_nano,
                        reason = %x.reason,
                        "trace span passed: it cannot be stored"
                    );
                }
                let mut h = health.lock().expect("lock");
                h.last_ok_unix = Some(now_nanos() / 1_000_000_000);
                h.last_error = None;
                h.consecutive_failures = 0;
                h.rejected += r.rejected.len() as i64;
            }
            Err(e) => {
                match &e {
                    StoreError::Unavailable(m) => {
                        tracing::warn!("traces: unavailable, retrying: {m}")
                    }
                    e => tracing::error!("traces: {e}"),
                }
                let mut h = health.lock().expect("lock");
                h.last_error = Some(e.to_string());
                h.consecutive_failures += 1;
            }
        }
        // Every pass reads only the corrections stored since the last one.
        let linked =
            tokio::time::timeout(POLL_DEADLINE, linker.pass(store.as_ref(), facts.as_ref()))
                .await
                .unwrap_or_else(|_| {
                    Err((
                        Default::default(),
                        StoreError::Unavailable("linking took over 5 minutes".into()),
                    ))
                });
        let (report, failed) = match linked {
            Ok(r) => (r, None),
            Err((r, e)) => (r, Some(e)),
        };
        if report.recorded > 0 {
            tracing::info!(
                boomerangs = report.recorded,
                "corrections after acceptance recorded"
            );
        }
        for u in &report.unlinked {
            tracing::warn!(
                event_id = %u.event_id,
                thread = %u.thread_id,
                reason = %u.reason,
                "correction after acceptance not linked"
            );
        }
        if let Some(e) = failed {
            tracing::warn!("linking corrections, retrying: {e}");
        }
        tokio::time::sleep(t.poll).await;
    }
}
