//! Plan §4.3 c11: the real `POST /v1/contracts` carries obligations under an
//! Idempotency-Key with Signals' 202/200/409 semantics, and rejects a body whose
//! obligations share an id (400, not frozen). Mirrors c3; uses MemStore.
use axum::body::Body;
use axum::http::Request;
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
async fn freeze_with_obligations_202_then_200_then_409() {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    let b = body(serde_json::json!([obligation("o1", "claim A")]));
    assert_eq!(
        post(&app, "k", &b).await,
        202,
        "first freeze with obligations"
    );
    assert_eq!(post(&app, "k", &b).await, 200, "replay same key + body");
    let changed = body(serde_json::json!([obligation("o1", "claim B")]));
    assert_eq!(
        post(&app, "k", &changed).await,
        409,
        "same key, a changed obligation"
    );
}

#[tokio::test]
async fn freeze_rejects_duplicate_obligation_ids() {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    let dup = body(serde_json::json!([
        obligation("dup", "A"),
        obligation("dup", "B")
    ]));
    assert_eq!(
        post(&app, "k", &dup).await,
        400,
        "duplicate ids are not frozen"
    );
}
