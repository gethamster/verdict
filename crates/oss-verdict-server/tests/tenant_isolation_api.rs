//! Tenant (organization) isolation at the API: evidence posted by one
//! organization that references another organization's attempt is rejected with
//! the error envelope as a 4xx (not a 500), while the same artifact digest used
//! by two organizations stays separate and each attaches its own evidence.
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_store::MemStore;
use std::sync::Arc;
use tower::ServiceExt;

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    let mut b = Request::builder().method(method).uri(path);
    if let Some(k) = key {
        b = b.header("idempotency-key", k);
    }
    let req = if let Some(body) = body {
        b.header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

fn freeze_body(tenant: &str) -> serde_json::Value {
    serde_json::json!({
        "tenant": tenant, "project": "p", "thread": "x", "version": 1,
        "checks": [], "obligations": [], "decision_refs": [], "content_hashes": {},
        "author_model": "claude-opus-5.5"
    })
}

fn attempt_body(tenant: &str, id: &str, contract_id: i64) -> serde_json::Value {
    serde_json::json!({
        "id": id, "thread_id": "x", "contract_id": contract_id,
        "tenant_id": tenant, "project_id": "p",
        "principal_issuer": "iss", "principal_subject": "sub",
        "environment_id": "env_4"
    })
}

fn evidence_body(
    tenant: &str,
    contract_id: i64,
    attempt_id: &str,
    digest: &str,
) -> serde_json::Value {
    serde_json::json!({
        "contract_id": contract_id, "obligation_id": "o1", "attempt_id": attempt_id,
        "artifact_digest": digest, "environment_id": "env_4", "procedure_id": "chk",
        "tenant_id": tenant, "principal_issuer": "iss", "principal_subject": "sub",
        "observation": {"result": "pass"}, "collection_status": "complete",
        "artifact_match": true, "artifact_kind": "git_tree"
    })
}

async fn freeze(app: &axum::Router, tenant: &str, key: &str) -> i64 {
    let (s, c) = send(
        app,
        "POST",
        "/v1/contracts",
        Some(key),
        Some(freeze_body(tenant)),
    )
    .await;
    assert_eq!(s, 202, "freeze {tenant}");
    c["contract"]["id"].as_i64().unwrap()
}

#[tokio::test]
async fn evidence_referencing_another_orgs_attempt_is_4xx() {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    let ca = freeze(&app, "org_a", "ca").await;
    let cb = freeze(&app, "org_b", "cb").await;

    // org_a registers attempt_1; org_b does not.
    let (s, _) = send(
        &app,
        "POST",
        "/v1/attempts",
        Some("aa"),
        Some(attempt_body("org_a", "attempt_1", ca)),
    )
    .await;
    assert_eq!(s, 202);

    // org_b posts evidence that points at org_a's attempt id.
    let (s, body) = send(
        &app,
        "POST",
        "/v1/evidence",
        Some("eb"),
        Some(evidence_body("org_b", cb, "attempt_1", "sha256:art")),
    )
    .await;
    assert!(
        (400..500).contains(&s),
        "cross-tenant attempt reference must be a 4xx, got {s}"
    );
    assert!(
        body["error"]["code"].as_str().is_some(),
        "error envelope present"
    );
    assert!(body["error"]["request_id"]
        .as_str()
        .is_some_and(|r| !r.is_empty()));
}

#[tokio::test]
async fn same_digest_two_orgs_each_attach_their_own() {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    let ca = freeze(&app, "org_a", "ca").await;
    let cb = freeze(&app, "org_b", "cb").await;
    send(
        &app,
        "POST",
        "/v1/attempts",
        Some("aa"),
        Some(attempt_body("org_a", "at_a", ca)),
    )
    .await;
    send(
        &app,
        "POST",
        "/v1/attempts",
        Some("ab"),
        Some(attempt_body("org_b", "at_b", cb)),
    )
    .await;

    // Both organizations reference the same digest, each against its own attempt;
    // the digest is registered per organization, so both succeed and stay apart.
    let (sa, _) = send(
        &app,
        "POST",
        "/v1/evidence",
        Some("ea"),
        Some(evidence_body("org_a", ca, "at_a", "sha256:same")),
    )
    .await;
    assert_eq!(sa, 202, "org_a evidence");
    let (sb, _) = send(
        &app,
        "POST",
        "/v1/evidence",
        Some("eb"),
        Some(evidence_body("org_b", cb, "at_b", "sha256:same")),
    )
    .await;
    assert_eq!(sb, 202, "org_b evidence");
}
