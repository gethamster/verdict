//! `oss-verdict-server`: the HTTP API over a store.
//!
//! - `DATABASE_URL`: where records live, `postgres://…` or `sqlite://PATH`.
//! - `OSS_VERDICT_ADDR`: the address to listen on (default `0.0.0.0:8080`).
//! - `OSS_VERDICT_MIGRATE=0`: do not apply migrations on start.

use oss_verdict_store::StoreUrl;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .json()
        .init();
    let url = std::env::var("DATABASE_URL")
        .map_err(|_| "DATABASE_URL must name the store: postgres://… or sqlite://PATH")?;
    let url = StoreUrl::parse(&url)?;
    if url == StoreUrl::Memory {
        return Err(
            "a server needs a store that keeps records: postgres://… or sqlite://PATH".into(),
        );
    }
    let migrate = std::env::var("OSS_VERDICT_MIGRATE").as_deref() != Ok("0");
    let store = url.open(migrate).await?;
    let addr = std::env::var("OSS_VERDICT_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, store = %url.redacted(), "listening");
    axum::serve(listener, oss_verdict_server::app(store))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
