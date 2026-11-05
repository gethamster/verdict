//! The trace routes: a thread's summary, ingestion status, and a clear answer
//! from a service that keeps no traces.
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::parse_traces;
use oss_verdict_store::{FactStore, MemFactStore, MemStore};
use serde_json::Value;
use std::sync::Arc;
use tower::ServiceExt;

async fn get(app: &axum::Router, path: &str) -> (u16, Value) {
    let res = app
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status().as_u16();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn with_fixture(name: &str) -> Arc<dyn FactStore> {
    let p = format!("{}/../../fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let v: Value = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
    let facts = MemFactStore::new();
    ingest(&facts, &parse_traces(&v).unwrap()).await.unwrap();
    Arc::new(facts)
}

#[tokio::test]
async fn a_threads_traces_are_summarized() {
    let facts = with_fixture("thread_correction_day3").await;
    let app = oss_verdict_server::app_with_facts(Arc::new(MemStore::new()), Some(facts), None);

    let (code, s) = get(&app, "/v1/traces/threads/thr_correction").await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["model_calls"], 1);
    assert_eq!(s["corrections_after_acceptance"], 1);
    assert_eq!(s["checks"][0]["check_id"], "chk_health");

    let (code, s) = get(&app, "/v1/traces/threads/no-such-thread").await;
    assert_eq!(
        (code, s["error"]["code"].as_str()),
        (404, Some("not_found"))
    );

    let (code, s) = get(&app, "/v1/traces/status").await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["spans_stored"], 8);
}

#[tokio::test]
async fn a_service_without_traces_says_so() {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    for path in ["/v1/traces/threads/thr_correction", "/v1/traces/status"] {
        let (code, s) = get(&app, path).await;
        assert_eq!(
            (code, s["error"]["code"].as_str()),
            (404, Some("traces_not_kept")),
            "{path}"
        );
    }
}
