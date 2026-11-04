//! `oss-verdict-server`: the HTTP API over a store.
//!
//! - `DATABASE_URL`: where records live, `postgres://…` or `sqlite://PATH`.
//! - `OSS_VERDICT_ADDR`: the address to listen on (default `0.0.0.0:8080`).
//! - `OSS_VERDICT_MIGRATE=0`: do not apply migrations on start.

use oss_verdict_store::StoreUrl;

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
    let migrate = std::env::var("OSS_VERDICT_MIGRATE").as_deref() != Ok("0");
    let store = url.open(migrate).await.map_err(|e| e.to_string())?;
    let addr = std::env::var("OSS_VERDICT_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("cannot listen on {addr}: {}", e.kind()))?;
    tracing::info!(%addr, store = %url.redacted(), "listening");
    axum::serve(listener, oss_verdict_server::app(store))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| e.to_string())
}
