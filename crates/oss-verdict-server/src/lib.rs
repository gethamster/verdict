//! oss-verdict HTTP service (axum 0.8).

pub mod attempts;
pub mod auth;
pub mod change_verdicts;
pub mod contracts;
pub mod error;
pub mod evidence;
pub mod health;
pub mod idempotency;
pub mod outcomes;
pub mod request_id;
pub mod runs;
pub mod traces;
pub mod verdicts;

use axum::{
    middleware,
    routing::{get, post},
    Router,
};
use oss_verdict_store::{FactStore, Store};
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn Store>,
    /// Trace facts, where the store keeps them.
    pub facts: Option<Arc<dyn FactStore>>,
    /// How reading traces is going, when this service reads them.
    pub feed: Option<traces::Feed>,
}

/// Build the router over a store that keeps no traces.
pub fn app(store: Arc<dyn Store>) -> Router {
    app_with_facts(store, None, None)
}

/// Build the router, with no authentication. Write routes go through the
/// Idempotency-Key layer. `feed` is set when this service itself reads traces
/// into `facts`.
pub fn app_with_facts(
    store: Arc<dyn Store>,
    facts: Option<Arc<dyn FactStore>>,
    feed: Option<traces::Feed>,
) -> Router {
    router(AppState { store, facts, feed }, None)
}

/// [`app_with_facts`] with every route but `/health` behind `credentials`: a
/// request needs a known bearer token whose credential allows the route's
/// operation in the organization the request names (see [`auth`]).
pub fn app_with_credentials(
    store: Arc<dyn Store>,
    facts: Option<Arc<dyn FactStore>>,
    feed: Option<traces::Feed>,
    credentials: auth::Credentials,
) -> Router {
    router(AppState { store, facts, feed }, Some(Arc::new(credentials)))
}

fn router(state: AppState, credentials: Option<Arc<auth::Credentials>>) -> Router {
    let writes = Router::new()
        .route("/v1/contracts", post(contracts::freeze))
        .route("/v1/attempts", post(attempts::record))
        .route("/v1/evidence", post(evidence::attach))
        .route("/v1/verdicts", post(verdicts::issue))
        .route("/v1/runs", post(runs::record))
        .route("/v1/change-verdicts", post(change_verdicts::bind))
        .route("/v1/outcomes", post(outcomes::record))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            idempotency::layer,
        ));
    let mut api = Router::new()
        .route("/v1/change-verdicts/{tenant}/{project}/{thread}/{repository}/{head}", get(change_verdicts::get))
        .route(
            "/v1/contracts/{tenant}/{project}/{thread}/{version}",
            get(contracts::get),
        )
        .route("/v1/attempts/{tenant}/{id}", get(attempts::get))
        .route("/v1/evidence", get(evidence::list))
        .route("/v1/evidence/latest", get(evidence::latest))
        .route("/v1/verdicts", get(verdicts::by_decision))
        .route("/v1/outcomes", get(outcomes::list))
        .route("/v1/metrics/boomerang-rate", get(outcomes::boomerang_rate))
        .route("/v1/metrics/attempts", get(outcomes::attempts_by))
        .route("/v1/traces/status", get(traces::status))
        .route("/v1/traces/threads/{thread_id}", get(traces::thread))
        .route("/v1/whoami", get(auth::whoami))
        .route(
            "/v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}/{environment_id}",
            get(verdicts::get),
        )
        .route(
            "/v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}/{environment_id}/report",
            get(verdicts::report),
        )
        .merge(writes);
    if credentials.is_some() {
        api = api.route_layer(middleware::from_fn(auth::authorize));
    }
    // `/health` is added after the route layer, so it stays open.
    let mut app = api
        .route("/health", get(health::health))
        .layer(middleware::from_fn(refuse_nul));
    if let Some(c) = credentials {
        app = app.layer(middleware::from_fn_with_state(c, auth::authenticate));
    }
    app.layer(middleware::from_fn(request_id::layer))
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
