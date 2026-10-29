use oss_evals_store::PgStore;
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .json()
        .init();
    let url = std::env::var("DATABASE_URL")?;
    let addr = std::env::var("OSS_EVALS_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let store = PgStore::connect(&url).await?;
    if std::env::var("OSS_EVALS_MIGRATE").as_deref() != Ok("0") {
        store.migrate().await?;
    }
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, "listening");
    axum::serve(listener, oss_evals_server::app(Arc::new(store)))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
