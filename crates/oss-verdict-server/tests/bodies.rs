//! Every write endpoint answers a malformed body with this service's JSON 400,
//! saying what is wrong, and leaves the Idempotency-Key free for the
//! corrected request.
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_store::MemStore;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

async fn post(
    app: &axum::Router,
    path: &str,
    key: &str,
    body: &str,
    json_type: bool,
) -> (u16, Value) {
    let mut b = Request::post(path).header("idempotency-key", key);
    if json_type {
        b = b.header("content-type", "application/json");
    }
    let res = app
        .clone()
        .oneshot(b.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = res.status().as_u16();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn write_bodies_answer_in_json() {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    // In order, so each corrected request has what it refers to.
    let routes: [(&str, Value, &str, Value); 4] = [
        (
            "/v1/contracts",
            json!({
                "tenant": "org", "project": "p", "thread": "x", "version": 1,
                "checks": [], "decision_refs": [], "content_hashes": {}, "author_model": "m",
                "obligations": [{
                    "id": "o1", "claim": "c", "kind": "outcome", "mandatory": true,
                    "applicability": "always", "scope": "s",
                    "evidence_requirement": {"producer": "chk", "required_coverage": "all"},
                    "acceptance_rule": "pass", "falsifier": "fail", "limitations": "l",
                    "origin": "explicit_user_requirement"
                }]
            }),
            "version",
            json!("one"),
        ),
        (
            "/v1/attempts",
            json!({
                "id": "a1", "thread_id": "x", "contract_id": 1, "tenant_id": "org",
                "project_id": "p", "principal_issuer": "i", "principal_subject": "s",
                "environment_id": "env"
            }),
            "contract_id",
            json!("one"),
        ),
        (
            "/v1/evidence",
            json!({
                "contract_id": 1, "obligation_id": "o1", "attempt_id": "a1",
                "artifact_digest": "sha256:art", "environment_id": "env", "procedure_id": "chk",
                "tenant_id": "org", "principal_issuer": "i", "principal_subject": "s",
                "observation": {"result": "pass"}, "collection_status": "complete",
                "artifact_match": true, "artifact_kind": "git_tree"
            }),
            "artifact_match",
            json!("yes"),
        ),
        (
            "/v1/verdicts",
            json!({
                "tenant": "org", "project": "p", "thread": "x", "version": 1,
                "artifact_digest": "sha256:art", "environment_id": "env",
                "runner_id": "r", "principal_issuer": "i", "principal_subject": "s"
            }),
            "version",
            json!("one"),
        ),
    ];
    for (path, good, field, wrong) in routes {
        let key = format!("key {path}");
        let mut typed = good.clone();
        typed[field] = wrong;
        let good = good.to_string();
        for (body, json_type, says) in [
            (typed.to_string(), true, "invalid type"),
            (good[..good.len() - 1].to_owned(), true, "not valid JSON"),
            (good.clone(), false, "Content-Type"),
        ] {
            let (status, err) = post(&app, path, &key, &body, json_type).await;
            assert_eq!(status, 400, "{path} ({says}): {err}");
            assert_eq!(err["error"]["code"], "bad_request", "{path}: {err}");
            assert!(err["error"]["request_id"].is_string(), "{path}: {err}");
            let msg = err["error"]["message"].as_str().unwrap();
            assert!(msg.contains(says), "{path}: expected {says:?} in {msg:?}");
        }
        let (status, body) = post(&app, path, &key, &good, true).await;
        assert_eq!(
            status, 202,
            "{path}: the key is free for the corrected body: {body}"
        );
    }
}
