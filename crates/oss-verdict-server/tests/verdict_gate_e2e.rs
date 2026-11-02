//! M3.5 acceptance: the gate behaviour matches the endpoint end to end. Freeze
//! a contract with one mandatory obligation, register an attempt, attach
//! evidence, then issue a verdict and check the decision and accepted_scope.
//! Fresh pass -> accept with scope; fresh fail -> reject with null scope.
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

fn freeze_body() -> serde_json::Value {
    serde_json::json!({
        "tenant": "org_1", "project": "p", "thread": "x", "version": 1,
        "checks": [],
        "obligations": [{
            "id": "o1", "claim": "outcome holds", "kind": "outcome", "mandatory": true,
            "applicability": "always", "scope": "s",
            "evidence_requirement": {"producer": "chk", "required_coverage": "all"},
            "acceptance_rule": "pass", "falsifier": "fail", "limitations": "l",
            "origin": "explicit_user_requirement"
        }],
        "decision_refs": [], "content_hashes": {}, "author_model": "claude-opus-5.5"
    })
}

fn attempt_body(contract_id: i64) -> serde_json::Value {
    serde_json::json!({
        "id": "attempt_1", "thread_id": "x", "contract_id": contract_id,
        "tenant_id": "org_1", "project_id": "p",
        "principal_issuer": "iss", "principal_subject": "sub",
        "environment_id": "env_4"
    })
}

fn evidence_body(contract_id: i64, result: &str) -> serde_json::Value {
    serde_json::json!({
        "contract_id": contract_id, "obligation_id": "o1", "attempt_id": "attempt_1",
        "artifact_digest": "sha256:art", "environment_id": "env_4",
        "procedure_id": "chk",
        "tenant_id": "org_1", "principal_issuer": "iss", "principal_subject": "sub",
        "observation": {"result": result}, "collection_status": "complete",
        "artifact_match": true, "artifact_kind": "git_tree"
    })
}

fn verdict_body() -> serde_json::Value {
    serde_json::json!({
        "tenant": "org_1", "project": "p", "thread": "x", "version": 1,
        "artifact_digest": "sha256:art", "environment_id": "env_4",
        "runner_id": "evaluator", "principal_issuer": "iss", "principal_subject": "sub"
    })
}

async fn drive(result: &str) -> serde_json::Value {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    let (s, c) = send(
        &app,
        "POST",
        "/v1/contracts",
        Some("c"),
        Some(freeze_body()),
    )
    .await;
    assert_eq!(s, 202, "freeze");
    let contract_id = c["contract"]["id"].as_i64().unwrap();
    let (s, _) = send(
        &app,
        "POST",
        "/v1/attempts",
        Some("a"),
        Some(attempt_body(contract_id)),
    )
    .await;
    assert_eq!(s, 202, "attempt");
    let (s, _) = send(
        &app,
        "POST",
        "/v1/evidence",
        Some("e"),
        Some(evidence_body(contract_id, result)),
    )
    .await;
    assert_eq!(s, 202, "evidence");
    let (s, v) = send(
        &app,
        "POST",
        "/v1/verdicts",
        Some("v"),
        Some(verdict_body()),
    )
    .await;
    assert_eq!(s, 202, "verdict");

    // The verdict reads back at its artifact binding.
    let (gs, gv) = send(
        &app,
        "GET",
        "/v1/verdicts/org_1/p/x/1/sha256:art",
        None,
        None,
    )
    .await;
    assert_eq!(gs, 200, "get verdict");
    assert_eq!(gv["decision"], v["decision"]);
    v
}

#[tokio::test]
async fn fresh_pass_accepts_with_scope() {
    let v = drive("pass").await;
    assert_eq!(v["decision"], "accept");
    assert_eq!(
        v["evaluator_version"],
        oss_verdict_schema::verdict::EVALUATOR_VERSION
    );
    assert!(!v["accepted_scope"].is_null(), "scope set on accept");
    assert_eq!(v["obligations"][0]["state"], "supported");
}

#[tokio::test]
async fn fresh_fail_rejects_with_null_scope() {
    let v = drive("fail").await;
    assert_eq!(v["decision"], "reject");
    assert!(v["accepted_scope"].is_null(), "no scope on reject");
    assert_eq!(v["obligations"][0]["state"], "contradicted");
}

#[tokio::test]
async fn absent_evidence_gathers() {
    // No evidence attached: a mandatory obligation with nothing to weigh is
    // unknown, so the gate gathers rather than accepts.
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    let (_, c) = send(
        &app,
        "POST",
        "/v1/contracts",
        Some("c"),
        Some(freeze_body()),
    )
    .await;
    let contract_id = c["contract"]["id"].as_i64().unwrap();
    send(
        &app,
        "POST",
        "/v1/attempts",
        Some("a"),
        Some(attempt_body(contract_id)),
    )
    .await;
    let (s, v) = send(
        &app,
        "POST",
        "/v1/verdicts",
        Some("v"),
        Some(verdict_body()),
    )
    .await;
    assert_eq!(s, 202);
    assert_eq!(v["decision"], "gather_evidence");
    assert_eq!(v["obligations"][0]["state"], "unknown");
    assert!(v["accepted_scope"].is_null());
}

/// Freeze the contract and register the attempt; returns the app and contract id.
async fn setup(freeze: serde_json::Value) -> (axum::Router, i64) {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    let (s, c) = send(&app, "POST", "/v1/contracts", Some("c"), Some(freeze)).await;
    assert_eq!(s, 202, "freeze");
    let id = c["contract"]["id"].as_i64().unwrap();
    let (s, _) = send(
        &app,
        "POST",
        "/v1/attempts",
        Some("a"),
        Some(attempt_body(id)),
    )
    .await;
    assert_eq!(s, 202, "attempt");
    (app, id)
}

#[tokio::test]
async fn malformed_evidence_is_refused_not_misjudged() {
    let (app, id) = setup(freeze_body()).await;
    let cases = [
        ("result", serde_json::json!({"result": "FAIL"})),
        ("result", serde_json::json!({})),
        (
            "confidence",
            serde_json::json!({"result": "pass", "confidence": "0.9"}),
        ),
        (
            "confidence",
            serde_json::json!({"result": "pass", "confidence": 1.5}),
        ),
    ];
    for (i, (field, observation)) in cases.into_iter().enumerate() {
        let mut body = evidence_body(id, "pass");
        body["observation"] = observation;
        let (s, b) = send(
            &app,
            "POST",
            "/v1/evidence",
            Some(&format!("e{i}")),
            Some(body),
        )
        .await;
        assert_eq!(s, 400, "case {i}");
        assert!(b["error"]["message"].as_str().unwrap().contains(field));
    }
    let mut body = evidence_body(id, "pass");
    body["collection_status"] = "Complete".into();
    let (s, _) = send(&app, "POST", "/v1/evidence", Some("es"), Some(body)).await;
    assert_eq!(s, 400, "collection_status");
}

#[tokio::test]
async fn contract_without_mandatory_obligations_is_not_judged() {
    let mut freeze = freeze_body();
    freeze["obligations"][0]["mandatory"] = false.into();
    let (app, _) = setup(freeze).await;
    let (s, b) = send(
        &app,
        "POST",
        "/v1/verdicts",
        Some("v"),
        Some(verdict_body()),
    )
    .await;
    assert_eq!(s, 400);
    assert!(b["error"]["message"]
        .as_str()
        .unwrap()
        .contains("mandatory"));
}

/// Attach one evidence body (after `edit`) and issue the verdict.
async fn judge(
    min_confidence: Option<f64>,
    edit: impl FnOnce(&mut serde_json::Value),
) -> serde_json::Value {
    let mut freeze = freeze_body();
    freeze["obligations"][0]["evidence_requirement"]["min_confidence"] = min_confidence.into();
    let (app, id) = setup(freeze).await;
    let mut e = evidence_body(id, "pass");
    edit(&mut e);
    let (s, _) = send(&app, "POST", "/v1/evidence", Some("e"), Some(e)).await;
    assert_eq!(s, 202, "evidence");
    let (s, v) = send(
        &app,
        "POST",
        "/v1/verdicts",
        Some("v"),
        Some(verdict_body()),
    )
    .await;
    assert_eq!(s, 202, "verdict");
    v
}

#[tokio::test]
async fn the_verdict_weighs_only_fresh_evidence_from_the_required_producer() {
    type Edit = fn(&mut serde_json::Value);
    let cases: [(&str, Option<f64>, Edit, &str, &str); 7] = [
        (
            "other environment",
            None,
            |e| e["environment_id"] = "env_9".into(),
            "unknown",
            "gather_evidence",
        ),
        (
            "artifact mismatch",
            None,
            |e| e["artifact_match"] = false.into(),
            "unknown",
            "gather_evidence",
        ),
        (
            "other digest",
            None,
            |e| e["artifact_digest"] = "sha256:other".into(),
            "unknown",
            "gather_evidence",
        ),
        (
            "other producer",
            None,
            |e| e["procedure_id"] = "other".into(),
            "unknown",
            "gather_evidence",
        ),
        (
            "could not run",
            None,
            |e| e["observation"]["result"] = "error".into(),
            "unknown",
            "gather_evidence",
        ),
        (
            "partial",
            None,
            |e| e["collection_status"] = "partial".into(),
            "inconclusive",
            "gather_evidence",
        ),
        (
            "low confidence",
            Some(0.8),
            |e| e["observation"]["confidence"] = 0.5.into(),
            "inconclusive",
            "gather_evidence",
        ),
    ];
    for (name, min, edit, state, decision) in cases {
        let v = judge(min, edit).await;
        assert_eq!(v["obligations"][0]["state"], state, "{name}");
        assert_eq!(v["decision"], decision, "{name}");
        assert!(v["accepted_scope"].is_null(), "{name}");
    }
    // Weighed evidence is recorded; ignored evidence is not.
    let v = judge(None, |e| e["environment_id"] = "env_9".into()).await;
    assert_eq!(v["obligations"][0]["evidence_ids"], serde_json::json!([]));
    let v = judge(Some(0.8), |e| e["observation"]["confidence"] = 0.9.into()).await;
    assert_eq!(v["obligations"][0]["state"], "supported");
    assert_eq!(v["obligations"][0]["evidence_ids"], serde_json::json!([1]));
}

#[tokio::test]
async fn new_writes_replay_and_refuse_a_changed_body() {
    let (app, id) = setup(freeze_body()).await;
    // attempt "a" was written by setup: replay, then a changed body.
    let (s, _) = send(
        &app,
        "POST",
        "/v1/attempts",
        Some("a"),
        Some(attempt_body(id)),
    )
    .await;
    assert_eq!(s, 200, "attempt replay");
    let mut changed = attempt_body(id);
    changed["thread_id"] = "y".into();
    let (s, _) = send(&app, "POST", "/v1/attempts", Some("a"), Some(changed)).await;
    assert_eq!(s, 409, "attempt changed body");

    for (path, body) in [
        ("/v1/evidence", evidence_body(id, "pass")),
        ("/v1/verdicts", verdict_body()),
    ] {
        let (s, _) = send(&app, "POST", path, Some("k"), Some(body.clone())).await;
        assert_eq!(s, 202, "{path} first");
        let (s, _) = send(&app, "POST", path, Some("k"), Some(body.clone())).await;
        assert_eq!(s, 200, "{path} replay");
        let mut changed = body;
        changed["principal_subject"] = "other".into();
        let (s, _) = send(&app, "POST", path, Some("k"), Some(changed)).await;
        assert_eq!(s, 409, "{path} changed body");
    }

    // A second verdict for the same artifact and evaluator is a conflict.
    let (s, _) = send(
        &app,
        "POST",
        "/v1/verdicts",
        Some("k2"),
        Some(verdict_body()),
    )
    .await;
    assert_eq!(s, 409, "verdict identity");
}

#[tokio::test]
async fn one_key_in_two_organizations_does_not_collide() {
    let app = oss_verdict_server::app(Arc::new(MemStore::new()));
    for tenant in ["org_1", "org_2"] {
        let mut freeze = freeze_body();
        freeze["tenant"] = tenant.into();
        let (s, _) = send(&app, "POST", "/v1/contracts", Some("same"), Some(freeze)).await;
        assert_eq!(s, 202, "{tenant}");
    }
}
