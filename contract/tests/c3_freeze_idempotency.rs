//! Plan §6.3: freeze idempotency on the real POST /v1/contracts.
//! FAILING BY DESIGN until the M1 card implements freeze (handler is 501).
use axum::{body::Body, http::Request};
use oss_verdict_store::MemStore;
use std::sync::Arc;
use tower::ServiceExt;

const BODY: &str = r#"{"tenant":"t","project":"p","thread":"x","version":1,"checks":[],"decision_refs":[],"content_hashes":{},"author_model":"claude-opus-5.5"}"#;

async fn post(app: &axum::Router, key: &str, body: &str) -> u16 {
    app.clone()
        .oneshot(
            Request::post("/v1/contracts")
                .header("content-type", "application/json")
                .header("idempotency-key", key)
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
        .as_u16()
}

#[tokio::test]
#[ignore = "failing by design: POST /v1/contracts returns 501 until the M1 card implements freeze"]
async fn freeze_202_then_200_then_409_then_503() {
    let store = Arc::new(MemStore::new());
    let app = oss_verdict_server::app(store.clone());
    assert_eq!(post(&app, "k", BODY).await, 202, "first write");
    assert_eq!(post(&app, "k", BODY).await, 200, "replay");
    assert_eq!(
        post(&app, "k", &BODY.replace("\"x\"", "\"y\"")).await,
        409,
        "changed body"
    );
    store.set_down(true);
    assert_eq!(post(&app, "k2", BODY).await, 503, "store down");
}
