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
        .layer(middleware::from_fn(refuse_nul))
        .layer(middleware::from_fn(request_id::layer))
        .with_state(state)
}

/// Postgres cannot store or compare a NUL character in text, so a request
/// whose path or query encodes one is a 400 on every store alike, never a
/// store error. A raw NUL cannot appear in a URI; `%00` is the only way to
/// send one.
async fn refuse_nul(
    req: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let encoded_nul = |s: &str| s.as_bytes().windows(3).any(|w| w == b"%00");
    let uri = req.uri();
    if encoded_nul(uri.path()) || uri.query().is_some_and(encoded_nul) {
        let rid = req
            .extensions()
            .get::<request_id::RequestId>()
            .map(|r| r.0.clone())
            .unwrap_or_default();
        return error::ApiError::bad_request("text cannot contain NUL characters", &rid)
            .into_response();
    }
    next.run(req).await
}
