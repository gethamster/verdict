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
//!   spans that arrive late (default 600).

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
    if let Some(t) = traces {
        let facts = facts.clone().ok_or_else(|| {
            "OSS_VERDICT_CLICKHOUSE_URL needs a Postgres store: traces are kept there".to_owned()
        })?;
        tokio::spawn(follow(t, store.clone(), facts));
    }
    let addr = std::env::var("OSS_VERDICT_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("cannot listen on {addr}: {}", e.kind()))?;
    tracing::info!(%addr, store = %url.redacted(), "listening");
    axum::serve(listener, oss_verdict_server::app_with_facts(store, facts))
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
        let reader = ClickHouseOtelReader::from_url(&url, &db).map_err(|e| e.to_string())?;
        Ok(Some(Self {
            reader,
            at: format!(
                "{}/{db}",
                oss_verdict_store::redact_url(&url).trim_end_matches('/')
            ),
            poll: Duration::from_secs(poll),
            overlap_nanos: i64::try_from(overlap.saturating_mul(1_000_000_000)).unwrap_or(i64::MAX),
        }))
    }
}

/// Read new spans into the fact store for as long as the server runs, and
/// turn new post-acceptance corrections into boomerang outcomes. An outage is
/// retried on the next poll; nothing here stops the API.
async fn follow(t: TraceSettings, store: Arc<dyn Store>, facts: Arc<dyn FactStore>) {
    tracing::info!(clickhouse = %t.at, "reading traces");
    let mut feed = TraceFeed::new(oss_verdict_server::traces::SOURCE, t.overlap_nanos, 1000);
    // Link once at start, then whenever new events arrive.
    let mut link = true;
    loop {
        match feed.poll(&t.reader, facts.as_ref()).await {
            Ok(s) => {
                if s.spans_inserted + s.events_inserted + s.spans_quarantined > 0 {
                    tracing::info!(
                        spans = s.spans_inserted,
                        events = s.events_inserted,
                        quarantined = s.spans_quarantined + s.events_quarantined,
                        "traces read"
                    );
                }
                link |= s.events_inserted > 0;
            }
            Err(StoreError::Unavailable(m)) => tracing::warn!("traces: unavailable, retrying: {m}"),
            Err(e) => tracing::error!("traces: {e}"),
        }
        if link {
            match oss_verdict_server::outcomes::link_corrections(store.as_ref(), facts.as_ref())
                .await
            {
                Ok(0) => link = false,
                Ok(n) => {
                    tracing::info!(boomerangs = n, "corrections after acceptance recorded");
                    link = false;
                }
                Err(e) => tracing::warn!("linking corrections, retrying: {e}"),
            }
        }
        tokio::time::sleep(t.poll).await;
    }
}
