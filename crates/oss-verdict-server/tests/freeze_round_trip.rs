//! A frozen contract returns its obligations unchanged on read. Idempotency and
//! duplicate-id rejection are covered by contract/tests/c11_freeze_obligations.rs.
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_store::MemStore;
use std::sync::Arc;
use tower::ServiceExt;

fn obligation(id: &str, claim: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id, "claim": claim, "kind": "preservation", "mandatory": true,
        "applicability": "always", "scope": "s",
        "evidence_requirement": {"producer": "p", "required_coverage": "all"},
        "acceptance_rule": "r", "falsifier": "f", "limitations": "l",
        "origin": "explicit_user_requirement"
    })
}

fn body(obligations: serde_json::Value) -> String {
    serde_json::json!({
        "tenant": "org_1", "project": "p", "thread": "x", "version": 1,
        "checks": [], "obligations": obligations, "decision_refs": [], "content_hashes": {},
        "author_model": "claude-opus-5.5"
    })
    .to_string()
}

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
async fn freeze_then_get_round_trips_obligations() {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    let obs = serde_json::json!([obligation("o1", "claim A")]);
    assert_eq!(post(&app, "k", &body(obs.clone())).await, 202);

    let res = app
        .clone()
        .oneshot(
            Request::get("/v1/contracts/org_1/p/x/1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let got: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(got["obligations"], obs);
    assert!(got["digest"].as_str().unwrap().starts_with("sha256:"));
}
