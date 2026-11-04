//! `GET /v1/verdicts?tenant=&decision_ref=` lists the verdicts that weighed a
//! decision: newest first, each record exactly as stored, with the ids of the
//! obligations citing it, never another organization's.
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_store::MemStore;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

async fn send(app: &axum::Router, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let mut b = Request::builder().method(method).uri(path);
    if body.is_some() {
        b = b
            .header("content-type", "application/json")
            .header("idempotency-key", format!("{method} {path} {}", rand_key()));
    }
    let req = b
        .body(body.map_or_else(Body::empty, |v| Body::from(v.to_string())))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn rand_key() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

fn obligation(id: &str, decision_ref: Option<&str>) -> Value {
    let mut o = json!({
        "id": id, "claim": "holds", "kind": "outcome", "mandatory": true,
        "applicability": "always", "scope": "s",
        "evidence_requirement": {"producer": "chk", "required_coverage": "all"},
        "acceptance_rule": "pass", "falsifier": "fail", "limitations": "l",
        "origin": "explicit_user_requirement"
    });
    if let Some(d) = decision_ref {
        o["decision_ref"] = json!(d);
    }
    o
}

/// Freeze `org/p/x vN` unless it is frozen already, record one attempt and a
/// pass for every obligation, and issue a verdict in `env`. Returns the
/// verdict record as GET by key returns it.
async fn judged(
    app: &axum::Router,
    org: &str,
    version: u32,
    obligations: Value,
    env: &str,
) -> Value {
    let path = format!("/v1/contracts/{org}/p/x/{version}");
    if send(app, "GET", &path, None).await.0 == 404 {
        let (s, c) = send(
            app,
            "POST",
            "/v1/contracts",
            Some(json!({
                "tenant": org, "project": "p", "thread": "x", "version": version,
                "checks": [], "obligations": obligations, "decision_refs": [],
                "content_hashes": {}, "author_model": "m"
            })),
        )
        .await;
        assert_eq!(s, 202, "freeze: {c}");
    }
    let (_, contract) = send(
        app,
        "GET",
        &format!("/v1/contracts/{org}/p/x/{version}"),
        None,
    )
    .await;
    let cid = contract["id"].as_i64().unwrap();
    let attempt = format!("a-{version}-{env}");
    let (s, b) = send(
        app,
        "POST",
        "/v1/attempts",
        Some(json!({
            "id": attempt, "thread_id": "x", "contract_id": cid, "tenant_id": org,
            "project_id": "p", "principal_issuer": "i", "principal_subject": "s",
            "environment_id": env
        })),
    )
    .await;
    assert_eq!(s, 202, "attempt: {b}");
    for o in obligations.as_array().unwrap() {
        let (s, b) = send(
            app,
            "POST",
            "/v1/evidence",
            Some(json!({
                "contract_id": cid, "obligation_id": o["id"], "attempt_id": attempt,
                "artifact_digest": "sha256:art", "environment_id": env, "procedure_id": "chk",
                "tenant_id": org, "principal_issuer": "i", "principal_subject": "s",
                "observation": {"result": "pass"}, "collection_status": "complete",
                "artifact_match": true, "artifact_kind": "git_tree"
            })),
        )
        .await;
        assert_eq!(s, 202, "evidence: {b}");
    }
    let (s, v) = send(
        app,
        "POST",
        "/v1/verdicts",
        Some(json!({
            "tenant": org, "project": "p", "thread": "x", "version": version,
            "artifact_digest": "sha256:art", "environment_id": env,
            "runner_id": "r", "principal_issuer": "i", "principal_subject": "s"
        })),
    )
    .await;
    assert_eq!(s, 202, "verdict: {v}");
    let (_, stored) = send(
        app,
        "GET",
        &format!("/v1/verdicts/{org}/p/x/{version}/sha256:art/{env}"),
        None,
    )
    .await;
    stored
}

fn app() -> axum::Router {
    oss_verdict_server::app(Arc::new(MemStore::new()))
}

#[tokio::test]
async fn verdicts_by_decision_newest_first_with_cited_ids() {
    let app = app();
    let v1 = judged(
        &app,
        "org",
        1,
        json!([obligation("o1", Some("D-1")), obligation("o2", None)]),
        "env-a",
    )
    .await;
    let v2 = judged(
        &app,
        "org",
        2,
        json!([obligation("o1", Some("D-2")), obligation("o3", Some("D-1"))]),
        "env-a",
    )
    .await;
    let _other = judged(
        &app,
        "org",
        3,
        json!([obligation("o1", Some("D-10"))]),
        "env-a",
    )
    .await;
    let v4 = judged(
        &app,
        "org",
        1,
        json!([obligation("o1", Some("D-1")), obligation("o2", None)]),
        "env-b",
    )
    .await;

    let (s, list) = send(
        &app,
        "GET",
        "/v1/verdicts?tenant=org&decision_ref=D-1",
        None,
    )
    .await;
    assert_eq!(s, 200, "{list}");
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 3, "{list:?}");
    for (entry, (want, ids)) in list
        .iter()
        .zip([(&v4, ["o1"]), (&v2, ["o3"]), (&v1, ["o1"])])
    {
        assert_eq!(
            &entry["verdict"], want,
            "the record exactly as GET by key returns it"
        );
        assert_eq!(entry["obligation_ids"], json!(ids));
    }

    let (_, page) = send(
        &app,
        "GET",
        "/v1/verdicts?tenant=org&decision_ref=D-1&limit=1",
        None,
    )
    .await;
    assert_eq!(page.as_array().unwrap().len(), 1);
    assert_eq!(page[0]["verdict"], v4);

    let (s, none) = send(
        &app,
        "GET",
        "/v1/verdicts?tenant=org&decision_ref=D-9",
        None,
    )
    .await;
    assert_eq!(
        (s, none),
        (200, json!([])),
        "an unknown decision is an empty list"
    );
}

#[tokio::test]
async fn decision_lookup_is_scoped_to_the_organization() {
    let app = app();
    let mine = judged(
        &app,
        "org-a",
        1,
        json!([obligation("o1", Some("D-1"))]),
        "env",
    )
    .await;
    let theirs = judged(
        &app,
        "org-b",
        1,
        json!([obligation("o1", Some("D-1"))]),
        "env",
    )
    .await;
    for (org, want) in [("org-a", &mine), ("org-b", &theirs)] {
        let (s, list) = send(
            &app,
            "GET",
            &format!("/v1/verdicts?tenant={org}&decision_ref=D-1"),
            None,
        )
        .await;
        assert_eq!(s, 200);
        assert_eq!(list.as_array().unwrap().len(), 1, "{org}: {list}");
        assert_eq!(&list[0]["verdict"], want);
    }
    let (_, none) = send(
        &app,
        "GET",
        "/v1/verdicts?tenant=org-c&decision_ref=D-1",
        None,
    )
    .await;
    assert_eq!(none, json!([]));
}

#[tokio::test]
async fn decision_lookup_refuses_bad_queries() {
    let app = app();
    for (query, says) in [
        ("", "tenant"),
        ("?decision_ref=D-1", "tenant"),
        ("?tenant=org", "decision_ref"),
        ("?tenant=org&decision_ref=", "decision_ref"),
        ("?tenant=org&decision_ref=D-1&limit=0", "limit"),
        ("?tenant=org&decision_ref=D-1&limit=1001", "limit"),
        ("?tenant=org&decision_ref=D-1&limit=ten", "limit"),
        ("?tenant=org&decision_ref=D-1&limit=-1", "limit"),
        ("?tenant=org&decision_ref=D-1&limit=+5", "limit"),
        ("?tenant=org&decision_ref=D-1&limt=5", "limt"),
        ("?tenant=org&decision_ref=D-1&before=0", "before"),
        ("?tenant=org&decision_ref=D-1&before=x", "before"),
        ("?tenant=org&decision_ref=%20", "decision_ref"),
        ("?tenant=%20&decision_ref=D-1", "tenant"),
    ] {
        let (s, body) = send(&app, "GET", &format!("/v1/verdicts{query}"), None).await;
        assert_eq!(s, 400, "{query}: {body}");
        assert_eq!(body["error"]["code"], "bad_request", "{query}: {body}");
        assert!(
            body["error"]["message"].as_str().unwrap().contains(says),
            "{query}: {body}"
        );
    }
    let (s, _) = send(
        &app,
        "GET",
        "/v1/verdicts?tenant=org&decision_ref=D-1&limit=1000",
        None,
    )
    .await;
    assert_eq!(s, 200, "the largest page is allowed");
}

#[tokio::test]
async fn every_verdict_is_reachable_by_paging() {
    let app = app();
    let obligations = json!([obligation("o1", Some("D-1"))]);
    let mut issued = Vec::new();
    for i in 0..101 {
        let v = judged(&app, "org", 1, obligations.clone(), &format!("env-{i}")).await;
        issued.push(v["id"].as_i64().unwrap());
    }
    issued.reverse(); // newest first

    let ids = |list: &Value| -> Vec<i64> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|e| e["verdict"]["id"].as_i64().unwrap())
            .collect()
    };
    let (_, first) = send(
        &app,
        "GET",
        "/v1/verdicts?tenant=org&decision_ref=D-1",
        None,
    )
    .await;
    assert_eq!(
        ids(&first),
        issued[..100],
        "the default page is the newest 100"
    );

    // Page by `before` until a short page: every verdict once, newest first.
    let mut seen: Vec<i64> = Vec::new();
    let mut before = None::<i64>;
    loop {
        let path = match before {
            None => "/v1/verdicts?tenant=org&decision_ref=D-1&limit=7".to_owned(),
            Some(b) => format!("/v1/verdicts?tenant=org&decision_ref=D-1&limit=7&before={b}"),
        };
        let (s, page) = send(&app, "GET", &path, None).await;
        assert_eq!(s, 200, "{page}");
        let page = ids(&page);
        seen.extend(&page);
        if page.len() < 7 {
            break;
        }
        before = page.last().copied();
    }
    assert_eq!(seen, issued, "every verdict exactly once, in order");
}

#[tokio::test]
async fn decision_ref_rule_holds_for_freeze_and_query() {
    let app = app();
    for (bad, says) in [
        (" D-1", "must not start or end with whitespace"),
        ("D-1\n", "must not start or end with whitespace"),
        ("D\t1", "must not contain control characters"),
        ("", "must not be empty"),
    ] {
        let (s, body) = send(
            &app,
            "POST",
            "/v1/contracts",
            Some(json!({
                "tenant": "org", "project": "p", "thread": "x", "version": 1,
                "checks": [], "obligations": [obligation("o1", Some(bad))],
                "decision_refs": [], "content_hashes": {}, "author_model": "m"
            })),
        )
        .await;
        assert_eq!(s, 400, "{bad:?}: {body}");
        let msg = body["error"]["message"].as_str().unwrap();
        assert!(
            msg.contains(&format!("decision_ref {says}")),
            "{bad:?}: {msg}"
        );
    }
    for (query, says) in [
        ("%20D-1", "must not start or end with whitespace"),
        ("D-1%0A", "must not start or end with whitespace"),
        ("D%091", "must not contain control characters"),
    ] {
        let (s, body) = send(
            &app,
            "GET",
            &format!("/v1/verdicts?tenant=org&decision_ref={query}"),
            None,
        )
        .await;
        assert_eq!(s, 400, "{query}: {body}");
        assert!(
            body["error"]["message"].as_str().unwrap().contains(says),
            "{query}: {body}"
        );
    }
}
