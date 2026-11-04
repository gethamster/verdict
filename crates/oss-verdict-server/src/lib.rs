//! oss-verdict HTTP service (axum 0.8).

pub mod attempts;
pub mod contracts;
pub mod error;
pub mod evidence;
pub mod health;
pub mod idempotency;
pub mod request_id;
pub mod verdicts;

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
        .route("/v1/attempts", post(attempts::record))
        .route("/v1/evidence", post(evidence::attach))
        .route("/v1/verdicts", post(verdicts::issue))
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
        .route("/v1/attempts/{tenant}/{id}", get(attempts::get))
        .route("/v1/evidence", get(evidence::list))
        .route("/v1/verdicts", get(verdicts::by_decision))
        .route(
            "/v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}/{environment_id}",
            get(verdicts::get),
        )
        .merge(writes)
        .layer(middleware::from_fn(request_id::layer))
        .with_state(state)
}
