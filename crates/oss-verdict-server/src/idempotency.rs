//! Idempotency-Key middleware (Signals' semantics):
//! first successful write -> 202; same key + same body -> 200 replay;
//! same key + different body (or still in flight) -> 409; store down -> 503.
//! Only the request hash and final status are stored, never response bodies.

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{
    body::{to_bytes, Body},
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use oss_verdict_store::IdemClaim;
use sha2::{Digest, Sha256};

pub const HEADER: &str = "idempotency-key";
const MAX_BODY: usize = 1 << 20;

fn has_nul(v: &serde_json::Value) -> bool {
    use serde_json::Value;
    match v {
        Value::String(s) => s.contains('\0'),
        Value::Array(a) => a.iter().any(has_nul),
        Value::Object(o) => o.iter().any(|(k, v)| k.contains('\0') || has_nul(v)),
        _ => false,
    }
}

pub(crate) type Object = serde_json::Map<String, serde_json::Value>;

/// A write's body as a JSON object, with its bytes; otherwise the 413 or 400
/// that says why it is not one.
pub(crate) async fn json_object(
    body: Body,
    rid: &str,
) -> Result<(axum::body::Bytes, Object), Response> {
    let bytes = to_bytes(body, MAX_BODY).await.map_err(|_| {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "body_too_large",
            "request body too large",
            rid,
        )
        .into_response()
    })?;
    let body = match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(serde_json::Value::Object(o)) => o,
        Ok(_) => {
            return Err(
                ApiError::bad_request("request body must be a JSON object", rid).into_response(),
            )
        }
        Err(e) => {
            return Err(
                ApiError::bad_request(format!("request body is not valid JSON: {e}"), rid)
                    .into_response(),
            )
        }
    };
    // Postgres cannot store a NUL character in text, so no store may.
    if body.iter().any(|(k, v)| k.contains('\0') || has_nul(v)) {
        return Err(
            ApiError::bad_request("text cannot contain NUL characters", rid).into_response(),
        );
    }
    Ok((bytes, body))
}

pub async fn layer(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let rid = req
        .extensions()
        .get::<RequestId>()
        .map(|r| r.0.clone())
        .unwrap_or_default();
    let Some(key) = req
        .headers()
        .get(HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|k| !k.is_empty() && k.len() <= 255)
        .map(str::to_owned)
    else {
        return ApiError::new(
            StatusCode::BAD_REQUEST,
            "idempotency_key_required",
            "Idempotency-Key header is required on writes",
            &rid,
        )
        .into_response();
    };
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let (parts, body) = req.into_parts();
    let (bytes, body) = match json_object(body, &rid).await {
        Ok(read) => read,
        Err(refused) => return refused,
    };
    // Scope is "METHOD path" plus the tenant, so two organizations reusing an
    // Idempotency-Key never collide, and plus the credential when requests are
    // authenticated, so one credential can neither replay nor block another's,
    // even another of the same caller.
    let tenant = ["tenant", "tenant_id"]
        .iter()
        .find_map(|k| body.get(*k).and_then(|t| t.as_str()))
        .unwrap_or_default();
    let scope = match parts.extensions.get::<crate::auth::Caller>() {
        Some(caller) => format!("{method} {path} {tenant} {}", caller.credential),
        None => {
            // Without credentials, nothing may pose as a write made with one.
            if body.get("principal_issuer").and_then(|i| i.as_str()) == Some(crate::auth::ISSUER) {
                return ApiError::bad_request(
                    format!(
                        "principal_issuer `{}` is kept for writes made with a credential, and \
                         this service does not authenticate",
                        crate::auth::ISSUER
                    ),
                    &rid,
                )
                .into_response();
            }
            format!("{method} {path} {tenant}")
        }
    };
    let hash = hex::encode(Sha256::digest(&bytes));

    match st.store.idem_claim(&scope, &key, &hash).await {
        Err(e) => ApiError::from_store(e, &rid).into_response(),
        Ok(IdemClaim::Mismatch) => ApiError::new(
            StatusCode::CONFLICT,
            "idempotency_key_reused",
            "Idempotency-Key was used with a different request body",
            &rid,
        )
        .into_response(),
        Ok(IdemClaim::InProgress) => ApiError::new(
            StatusCode::CONFLICT,
            "idempotency_in_progress",
            "a request with this Idempotency-Key is still in progress",
            &rid,
        )
        .into_response(),
        Ok(IdemClaim::Replay { .. }) => (
            StatusCode::OK,
            Json(serde_json::json!({ "replayed": true, "idempotency_key": key })),
        )
            .into_response(),
        Ok(IdemClaim::New) => {
            let res = next
                .run(Request::from_parts(parts, Body::from(bytes)))
                .await;
            if res.status().is_success() {
                if let Err(e) = st.store.idem_complete(&scope, &key, 202).await {
                    // The write itself succeeded; a retry replays or reclaims.
                    tracing::error!(request_id = %rid, "idempotency complete failed: {e}");
                    return ApiError::store_unavailable(&rid).into_response();
                }
                let (mut p, b) = res.into_parts();
                p.status = StatusCode::ACCEPTED;
                Response::from_parts(p, b)
            } else {
                // A failed request does not burn the key. If the release fails
                // too, the key is reclaimed once its lease expires.
                if let Err(e) = st.store.idem_release(&scope, &key).await {
                    tracing::warn!(request_id = %rid, "idempotency release failed: {e}");
                }
                res
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{middleware, routing::post, Router};
    use http_body_util::BodyExt;
    use oss_verdict_store::MemStore;
    use std::sync::Arc;
    use tower::ServiceExt;

    fn app(store: Arc<MemStore>) -> Router {
        let state = AppState {
            store,
            facts: None,
            feed: None,
        };
        Router::new()
            .route("/w", post(|| async { "ok" }))
            .route_layer(middleware::from_fn_with_state(state.clone(), layer))
            .layer(middleware::from_fn(crate::request_id::layer))
            .with_state(state)
    }

    async fn send(app: &Router, key: Option<&str>, body: &str) -> (StatusCode, serde_json::Value) {
        let mut b = Request::post("/w");
        if let Some(k) = key {
            b = b.header(HEADER, k);
        }
        let res = app
            .clone()
            .oneshot(b.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap();
        let s = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            s,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    #[tokio::test]
    async fn semantics_202_200_409_503() {
        let store = Arc::new(MemStore::new());
        let a = app(store.clone());
        assert_eq!(send(&a, Some("k1"), "{}").await.0, StatusCode::ACCEPTED);
        assert_eq!(send(&a, Some("k1"), "{}").await.0, StatusCode::OK);
        let (s, body) = send(&a, Some("k1"), "{\"x\":1}").await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(body["error"]["code"], "idempotency_key_reused");
        store.set_down(true);
        let (s, body) = send(&a, Some("k2"), "{}").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"]["code"], "store_unavailable");
        assert!(body["error"]["request_id"]
            .as_str()
            .is_some_and(|r| !r.is_empty()));
    }

    #[tokio::test]
    async fn missing_key_is_400() {
        let a = app(Arc::new(MemStore::new()));
        assert_eq!(send(&a, None, "{}").await.0, StatusCode::BAD_REQUEST);
    }
}
