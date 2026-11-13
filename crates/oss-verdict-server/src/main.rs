//! `oss-verdict-server`: the HTTP API over a store.
//!
//! - `OSS_VERDICT_CREDENTIALS`: who may do what, as a JSON array of
//!   `{"caller_id", "tenant_id", "token_sha256", "allowed_operations"}`
//!   (see `docs/server.md`). Every route but `/health` then needs a bearer
//!   token.
//! - `OSS_VERDICT_AUTH=none`: serve without authentication instead. One of the
//!   two is required.
//! - `DATABASE_URL` (or `VERDICT_DATABASE_URL`): where records live,
//!   `postgres://…` or `sqlite://PATH`.
//! - `OSS_VERDICT_DB_MAX_CONNS` (or `VERDICT_DB_MAX_CONNS`): maximum Postgres
//!   pool connections (default 10).
//! - `OSS_VERDICT_ADDR`: the address to listen on (default `0.0.0.0:8080`, or
//!   `127.0.0.1:8080` without authentication).
//! - `OSS_VERDICT_MIGRATE=0`: do not apply migrations on start.
//! - `OSS_VERDICT_CLICKHOUSE_URL`: read OTel traces from this ClickHouse HTTP
//!   endpoint (for example `http://otel:otel@localhost:8123`). Needs Postgres.
//! - `OSS_VERDICT_CLICKHOUSE_DATABASE`: the database holding `otel_traces`
//!   (default `otel`).
//! - `OSS_VERDICT_TRACE_POLL_SECS`: how often to read new spans (default 10).
//! - `OSS_VERDICT_TRACE_OVERLAP_SECS`: the overlap, how far before the last
//!   span read each read starts, to catch spans that reach ClickHouse late
//!   (default 600).
//! - `OSS_VERDICT_TRACE_MAX_SPAN_SECS`: how long a span may last and still be
//!   sure to be read (default 86400); a longer one may be missed.

use oss_verdict_server::auth::{self, Credentials};
use oss_verdict_server::traces::{self, Feed, FeedHealth};
use oss_verdict_store::{
    ClickHouseOtelReader, FactStore, PollReport, ProbeCause, Store, StoreUrl, TraceFeed,
};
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

/// Where the credentials are described.
const DOCS: &str =
    "https://github.com/gethamster/oss-verdict/blob/main/docs/server.md#authentication";

/// The address to listen on when `OSS_VERDICT_ADDR` is not set: every
/// interface with authentication, this machine only without it.
fn default_addr(authenticated: bool) -> &'static str {
    if authenticated {
        "0.0.0.0:8080"
    } else {
        "127.0.0.1:8080"
    }
}

/// The credentials to require, or `None` to serve without authentication
/// (only when `OSS_VERDICT_AUTH=none` says so).
fn credentials_from_env() -> Result<Option<Credentials>, String> {
    use std::env::{var, VarError};
    let none = "OSS_VERDICT_AUTH=none";
    // Set to anything but `none`, even to nothing, is a mistake to fix.
    let auth = var("OSS_VERDICT_AUTH").ok();
    let raw = match var(auth::VAR) {
        Ok(raw) => Some(raw),
        Err(VarError::NotPresent) => None,
        Err(VarError::NotUnicode(_)) => return Err(format!("{} is not valid UTF-8", auth::VAR)),
    };
    match (auth.as_deref(), raw) {
        (Some("none"), Some(_)) => Err(format!("{none} and {} are both set: unset one", auth::VAR)),
        (Some("none"), None) => {
            tracing::warn!(
                "{none}: no authentication; anything that can reach this service can read and \
                 write every record, and each write records the principal it gives. It listens \
                 on 127.0.0.1 unless OSS_VERDICT_ADDR says otherwise"
            );
            Ok(None)
        }
        (Some(_), _) => Err(format!(
            "OSS_VERDICT_AUTH takes only `none`; to require tokens, unset it and set {}",
            auth::VAR
        )),
        (None, Some(raw)) => Credentials::parse(&raw).map(Some),
        (None, None) => Err(format!(
            "set {} to the credentials that may use this service (a JSON array, on one \
             line; see {DOCS}), or {none} to serve without authentication",
            auth::VAR
        )),
    }
}

async fn serve() -> Result<(), String> {
    let credentials = credentials_from_env()?;
    let url = std::env::var("DATABASE_URL")
        .or_else(|_| std::env::var("VERDICT_DATABASE_URL"))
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
        // Refused credentials stop the service now. Anything else (a host
        // that is not up yet, a table the Collector has not created yet,
        // columns the reader does not expect) is logged, and the loop retries.
        match t.reader.probe().await {
            Ok(()) => {}
            Err(e) if e.access_refused() => {
                return Err(format!(
                    "cannot read traces from {}: {e}\ncheck the user and password in \
                     OSS_VERDICT_CLICKHOUSE_URL, and that the user may read otel_traces",
                    t.at
                ))
            }
            Err(e) => {
                let check = match e.cause() {
                    ProbeCause::Unreachable => {
                        "; check the host and port in OSS_VERDICT_CLICKHOUSE_URL"
                    }
                    ProbeCause::NoDatabase => "; check OSS_VERDICT_CLICKHOUSE_DATABASE",
                    ProbeCause::NoTable => {
                        "; the Collector creates otel_traces when it first writes, or check \
                         OSS_VERDICT_CLICKHOUSE_DATABASE"
                    }
                    ProbeCause::ColumnsDiffer => {
                        "; otel_traces does not have the columns of the Collector's ClickHouse \
                         exporter that this service reads"
                    }
                    ProbeCause::AccessRefused | ProbeCause::Other => "",
                };
                tracing::warn!(
                    clickhouse = %t.at,
                    "cannot read traces yet, retrying: {e}{check}"
                )
            }
        }
        let health: Feed = Arc::new(std::sync::Mutex::new(FeedHealth::new(
            t.poll.as_secs(),
            POLL_DEADLINE.as_secs(),
            now_nanos() / 1_000_000_000,
        )));
        feed = Some(health.clone());
        let poll = t.poll;
        let looping = tokio::spawn(follow(t, facts.clone(), health.clone()));
        // Linking runs on its own, so a slow store cannot hold up reading.
        let linking = tokio::spawn(link(poll, store.clone(), facts.clone(), health.clone()));
        tokio::spawn(async move {
            let why = match looping.await {
                Ok(()) => "trace reading stopped".to_owned(),
                Err(e) => format!("trace reading stopped: {e}"),
            };
            tracing::error!("{why}");
            linking.abort();
            traces::health(&health).stop(why);
        });
    }
    let addr = std::env::var("OSS_VERDICT_ADDR")
        .unwrap_or_else(|_| default_addr(credentials.is_some()).into());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("cannot listen on {addr}: {}", e.kind()))?;
    let app = match credentials {
        Some(c) => {
            tracing::info!(%addr, store = %url.redacted(), credentials = c.len(), "listening");
            oss_verdict_server::app_with_credentials(store, facts, feed, c)
        }
        None => {
            tracing::info!(%addr, store = %url.redacted(), "listening without authentication");
            oss_verdict_server::app_with_facts(store, facts, feed)
        }
    };
    axum::serve(listener, app)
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
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(
                "OSS_VERDICT_CLICKHOUSE_URL must be ClickHouse's HTTP endpoint, starting with \
                 http:// or https://"
                    .into(),
            );
        }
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

/// Read new spans into the fact store for as long as the server runs. A
/// failed poll is retried on the next; nothing here stops the API. How it is
/// going is kept in `health`, which `/v1/traces/status` shows.
async fn follow(t: TraceSettings, facts: Arc<dyn FactStore>, health: Feed) {
    tracing::info!(clickhouse = %t.at, "reading traces");
    let mut feed = TraceFeed::new(traces::SOURCE, t.overlap_nanos, 1000);
    loop {
        // What a poll did is reported even when it stopped part way.
        let (r, polled) = traces::poll_once(
            &mut feed,
            &t.reader,
            facts.as_ref(),
            now_nanos(),
            POLL_DEADLINE,
            &health,
        )
        .await;
        log_report(&r);
        // An outage is a warning until it has lasted a while.
        if let traces::Polled::Failed { failure: f, .. } = polled {
            if f.alarming {
                tracing::error!("reading traces, retrying: {}", f.message)
            } else {
                tracing::warn!("reading traces, retrying: {}", f.message)
            }
        }
        tokio::time::sleep(t.poll).await;
    }
}

/// Turn new post-acceptance corrections into boomerang outcomes, once every
/// `every`, for as long as the server runs. Each pass reads only the
/// corrections stored since the last one. A pass that fails is logged and
/// retried; what it did before failing is still logged and counted.
async fn link(every: Duration, store: Arc<dyn Store>, facts: Arc<dyn FactStore>, health: Feed) {
    let mut linker = oss_verdict_server::outcomes::Linker::default();
    loop {
        let passed =
            tokio::time::timeout(POLL_DEADLINE, linker.pass(store.as_ref(), facts.as_ref())).await;
        let (report, failed) = match passed {
            Ok(Ok(r)) => (r, None),
            Ok(Err(e)) => (linker.take_report(), Some(e)),
            Err(_) => (
                linker.take_report(),
                Some(oss_verdict_store::StoreError::Unavailable(format!(
                    "a linking pass took over {} seconds and was stopped",
                    POLL_DEADLINE.as_secs()
                ))),
            ),
        };
        for l in &report.recorded {
            tracing::info!(
                event_id = %l.event_id,
                tenant = %l.tenant_id,
                verdict = l.verdict_id,
                "correction after acceptance recorded as a boomerang"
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
        match &failed {
            Some(e @ oss_verdict_store::StoreError::Unavailable(_)) => {
                tracing::warn!("linking corrections, retrying: {e}")
            }
            Some(e) => tracing::error!("linking corrections, retrying: {e}"),
            None => {}
        }
        traces::health(&health).linking.record(
            report.recorded.len(),
            report.unlinked.len(),
            failed.map(|e| e.to_string()),
            now_nanos() / 1_000_000_000,
        );
        tokio::time::sleep(every).await;
    }
}

/// Log what a poll stored, and each row it passed.
fn log_report(r: &PollReport) {
    let s = r.stats;
    if s.spans_inserted + s.events_inserted + s.spans_quarantined + s.events_quarantined > 0 {
        tracing::info!(
            spans = s.spans_inserted,
            events = s.events_inserted,
            quarantined = s.spans_quarantined + s.events_quarantined,
            "traces read"
        );
    }
    for x in &r.rejected {
        match &x.event {
            Some(event) => tracing::error!(
                trace_id = %x.position.trace_id,
                span_id = %x.position.span_id,
                event_name = %event.name,
                event_id = %event.id,
                span_stored = event.span_stored,
                reason = %x.reason,
                "trace event not stored"
            ),
            None => tracing::error!(
                trace_id = %x.position.trace_id,
                span_id = %x.position.span_id,
                end_unix_nano = x.position.end_unix_nano,
                reason = %x.reason,
                "trace span not stored"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn without_authentication_it_listens_on_this_machine_only() {
        assert_eq!(super::default_addr(false), "127.0.0.1:8080");
        assert_eq!(super::default_addr(true), "0.0.0.0:8080");
    }
}
