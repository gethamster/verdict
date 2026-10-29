//! oss-verdict HTTP service (axum 0.8).

pub mod contracts;
pub mod error;
pub mod health;
pub mod idempotency;
pub mod request_id;

use axum::{
    middleware,
    routing::{get, post},
    Router,
};
use oss_verdict_store::Store;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn Store>,
}

/// Build the router. Write routes go through the Idempotency-Key layer.
pub fn app(store: Arc<dyn Store>) -> Router {
    let state = AppState { store };
    let writes = Router::new()
        .route("/v1/contracts", post(contracts::freeze))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            idempotency::layer,
        ));
    Router::new()
        .route("/health", get(health::health))
        .route(
            "/v1/contracts/{tenant}/{project}/{thread}/{version}",
            get(contracts::get),
        )
        .merge(writes)
        .layer(middleware::from_fn(request_id::layer))
        .with_state(state)
}
