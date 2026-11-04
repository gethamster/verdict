//! /health returns 200 with the store up, and the 503 error envelope with it down.
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use oss_verdict_store::MemStore;
use std::sync::Arc;
use tower::ServiceExt;

async fn get(store: Arc<MemStore>) -> (u16, serde_json::Value) {
    let res = oss_verdict_server::app(store)
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let s = res.status().as_u16();
    let b = res.into_body().collect().await.unwrap().to_bytes();
    (s, serde_json::from_slice(&b).unwrap())
}

#[tokio::test]
async fn health_up_is_200_with_migration_version() {
    let (s, b) = get(Arc::new(MemStore::new())).await;
    assert_eq!(s, 200);
    assert_eq!(b["status"], "ok");
    assert!(b["migration_version"].is_i64());
}

#[tokio::test]
async fn health_down_is_503_envelope() {
    let st = Arc::new(MemStore::new());
    st.set_down(true);
    let (s, b) = get(st).await;
    assert_eq!(s, 503);
    let e = &b["error"];
    assert_eq!(e["code"], "store_unavailable");
    assert!(e["message"].is_string());
    assert!(e["request_id"].as_str().is_some_and(|r| !r.is_empty()));
}
