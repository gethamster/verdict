//! `POST /v1/runs`: a run's attempt, evidence and verdict in one request,
//! stored whole or not at all. Its verdict weighs only the evidence the
//! request carries. It needs `attempt:write`, `evidence:write` and
//! `verdict:issue` together, records the credential's caller on all three
//! records, and leaves the separate write routes as they were. Also
//! `GET /v1/evidence/latest` and what `/health` says the service can do. A
//! run with `redo` replaces the verdict there with a new revision, and needs
//! `verdict:redo` as well. The same scenarios run on the in-memory store,
//! SQLite and Postgres.

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_server::auth::Credentials;
use oss_verdict_store::{MemStore, Store, StoreUrl};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tower::ServiceExt;

/// Can do everything in the organization.
const CI: &str = "ovt_ci-token-0000000000000000000000000000000001";
/// Can do everything in the organization, but writes only for `gate-env`.
const GATE: &str = "ovt_gate-token-00000000000000000000000000000001";

/// Can do everything in the organization, and redo verdicts.
const OPERATOR: &str = "ovt_operator-token-0000000000000000000000001";
/// Like `OPERATOR`, but writes only for `gate-env`.
const GATE_OPERATOR: &str = "ovt_gate-operator-token-00000000000000000001";

/// What recording a run needs.
const RUN_OPS: [&str; 3] = ["attempt:write", "evidence:write", "verdict:issue"];

/// A token whose credential allows every operation but `op`.
fn without(op: &str) -> String {
    format!("ovt_without-{op}-token-000000000000000000000001")
}

fn credentials(org: &str) -> Credentials {
    let all = [
        "read",
        "contract:freeze",
        "attempt:write",
        "evidence:write",
        "verdict:issue",
    ];
    let grant = |caller: &str, token: &str, ops: &[&str]| {
        json!({"caller_id": caller, "tenant_id": org,
               "token_sha256": hex::encode(Sha256::digest(token.as_bytes())),
               "allowed_operations": ops})
    };
    let mut gate = grant("gate", GATE, &all);
    gate["environments"] = json!(["gate-env"]);
    let redo: Vec<&str> = all.iter().copied().chain(["verdict:redo"]).collect();
    let mut gate_operator = grant("gate-operator", GATE_OPERATOR, &redo);
    gate_operator["environments"] = json!(["gate-env"]);
    let mut list = vec![
        grant("ci", CI, &all),
        gate,
        grant("operator", OPERATOR, &redo),
        gate_operator,
    ];
    for op in RUN_OPS {
        let rest: Vec<&str> = all.iter().copied().filter(|o| *o != op).collect();
        list.push(grant(&format!("without-{op}"), &without(op), &rest));
    }
    Credentials::parse(&Value::Array(list).to_string()).unwrap()
}

struct Reply {
    status: u16,
    body: Value,
    raw: String,
}

struct Api(axum::Router);

impl Api {
    async fn send(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Reply {
        let mut b = Request::builder().method(method).uri(path);
        if let Some(t) = token {
            b = b.header("authorization", format!("Bearer {t}"));
        }
        let req = match body {
            Some(v) => {
                // A key of its own for every body, so no write is a replay.
                let key = hex::encode(Sha256::digest(format!("{path}{v}").as_bytes()));
                b.header("idempotency-key", key)
                    .header("content-type", "application/json")
                    .body(Body::from(v.to_string()))
                    .unwrap()
            }
            None => b.body(Body::empty()).unwrap(),
        };
        let res = self.0.clone().oneshot(req).await.unwrap();
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            raw: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    async fn get(&self, path: &str, token: Option<&str>) -> Reply {
        self.send("GET", path, token, None).await
    }

    async fn post(&self, path: &str, token: Option<&str>, body: &Value) -> Reply {
        self.send("POST", path, token, Some(body)).await
    }
}

/// Obligations `a` (check `ca`) and `b` (check `cb`), both mandatory.
fn contract(org: &str) -> Value {
    let obligation = |id: &str, check: &str| {
        json!({
            "id": id, "claim": "it holds", "kind": "outcome", "mandatory": true,
            "applicability": "always", "scope": "s",
            "evidence_requirement": {"producer": check, "required_coverage": "all"},
            "acceptance_rule": "pass", "falsifier": "fail", "limitations": "l",
            "origin": "explicit_user_requirement"
        })
    };
    json!({
        "tenant": org, "project": "p", "thread": "x", "version": 1,
        "checks": [], "obligations": [obligation("a", "ca"), obligation("b", "cb")],
        "decision_refs": [], "content_hashes": {}, "author_model": "m"
    })
}

fn piece(obligation: &str, check: &str, result: &str) -> Value {
    json!({
        "obligation_id": obligation, "procedure_id": check,
        "observation": {"result": result, "duration_ms": 5},
        "collection_status": "complete", "artifact_match": true
    })
}

/// A run of the files `sha256:art` in `env`, with a pass for each obligation
/// and a principal the service must not take from the body.
fn run(org: &str, attempt: &str, env: &str) -> Value {
    json!({
        "tenant": org, "project": "p", "thread": "x", "version": 1,
        "artifact_digest": "sha256:art", "environment_id": env,
        "principal_issuer": "forged-issuer", "principal_subject": "forged-subject",
        "attempt": {"id": attempt, "thread_id": "trace-1"},
        "artifact_kind": "manifest",
        "evidence": [piece("a", "ca", "pass"), piece("b", "cb", "pass")],
        "runner_id": "r", "limitations": ["l"]
    })
}

fn principal(record: &Value) -> (&str, &str) {
    (
        record["principal_issuer"].as_str().unwrap_or("?"),
        record["principal_subject"].as_str().unwrap_or("?"),
    )
}

fn refused(r: &Reply, status: u16, code: &str, what: &str) {
    assert_eq!(r.status, status, "{what}: {}", r.raw);
    assert_eq!(r.body["error"]["code"], code, "{what}: {}", r.raw);
}

/// "obligation:ids;..." for a verdict record, in the verdict's order.
fn cited(verdict: &Value) -> String {
    let rows: Vec<String> = verdict["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| {
            format!(
                "{}:{}",
                o["obligation_id"].as_str().unwrap(),
                o["evidence_ids"]
            )
        })
        .collect();
    rows.join(";")
}

async fn scenario(store: Arc<dyn Store>, org: &str) {
    let api = Api(oss_verdict_server::app_with_credentials(
        store,
        None,
        None,
        credentials(org),
    ));
    let ci = Some(CI);
    let evidence_for = |cid: i64| format!("/v1/evidence?tenant={org}&contract={cid}");
    let verdict_in = |env: &str| format!("/v1/verdicts/{org}/p/x/1/sha256:art/{env}");

    // The service says it records runs, to anyone.
    let r = api.get("/health", None).await;
    assert_eq!(r.status, 200, "{}", r.raw);
    assert_eq!(r.body["features"], json!(["runs"]), "{}", r.raw);

    let r = api.post("/v1/contracts", ci, &contract(org)).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let cid = r.body["contract"]["id"].as_i64().unwrap();
    let contract_digest = r.body["contract"]["digest"].clone();

    // What an aborted run leaves behind, through the separate routes: a fail
    // for `a`, for the same files in the same environment.
    let stray = json!({
        "id": "stray", "thread_id": "x", "contract_id": cid, "tenant_id": org,
        "project_id": "p", "principal_issuer": "i", "principal_subject": "s",
        "environment_id": "env"
    });
    let r = api.post("/v1/attempts", ci, &stray).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let fail = json!({
        "contract_id": cid, "obligation_id": "a", "attempt_id": "stray",
        "artifact_digest": "sha256:art", "environment_id": "env", "procedure_id": "ca",
        "tenant_id": org, "principal_issuer": "i", "principal_subject": "s",
        "observation": {"result": "fail"}, "collection_status": "complete",
        "artifact_match": true
    });
    let r = api.post("/v1/evidence", ci, &fail).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let stray_id = r.body["id"].as_i64().unwrap();

    // One request records the run. Its verdict weighs its own two passes
    // and never the fail stored before it.
    let change_path = format!("/v1/change-verdicts/{org}/studio-project/thread/repository/head");
    assert_eq!(api.get(&change_path, ci).await.body, json!([]));
    let mut invalid = run(org, "invalid", "env");
    invalid["change"] =
        json!({"project":"studio-project","thread":"thread","repository":"repository","head":" "});
    assert_eq!(api.post("/v1/runs", ci, &invalid).await.status, 400);
    invalid["change"]["head"] = json!("head");
    invalid["attempt"]["generation_settings"] = json!(false);
    assert_eq!(api.post("/v1/runs", ci, &invalid).await.status, 400);
    invalid["attempt"]["generation_settings"] = json!({"_oss_verdict_change":{}});
    assert_eq!(api.post("/v1/runs", ci, &invalid).await.status, 400);
    invalid["change"] = Value::Null;
    assert_eq!(api.post("/v1/runs", ci, &invalid).await.status, 400);
    assert_eq!(api.get(&change_path, ci).await.body, json!([]));
    let mut delivered = run(org, "at-1", "env");
    delivered["change"] = json!({"project":"studio-project","thread":"thread","repository":"repository","head":"head"});
    delivered["attempt"]["generation_settings"] = json!({"temperature":0.2});
    let r = api.post("/v1/runs", ci, &delivered).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(r.body["attempt"]["generation_settings"]["temperature"], 0.2);
    let (e1, e2) = (
        r.body["evidence"][0]["id"].as_i64().unwrap(),
        r.body["evidence"][1]["id"].as_i64().unwrap(),
    );
    assert!(e1 != stray_id && e2 != stray_id && e1 != e2, "{}", r.raw);
    assert_eq!(r.body["verdict"]["decision"], "accept", "{}", r.raw);
    assert_eq!(
        cited(&r.body["verdict"]),
        format!("a:[{e1}];b:[{e2}]"),
        "{}",
        r.raw
    );
    // A report is made from the verdict and only its cited records, never the stray failure.
    let report = api.get(&format!("{}/report", verdict_in("env")), ci).await;
    assert_eq!(report.status, 200, "{}", report.raw);
    assert_eq!(report.body["verdict"]["decision"], "accept");
    assert_eq!(
        report.body["contract"]["obligations"][0]["claim"],
        "it holds"
    );
    let ids: Vec<_> = report.body["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, vec![e1, e2]);
    assert_eq!(
        api.get(&format!("{}/report", verdict_in("missing")), ci)
            .await
            .status,
        404
    );

    let verdict_id = r.body["verdict"]["id"].as_i64().unwrap();
    let read = api.get(&change_path, ci).await;
    assert_eq!(read.status, 200, "{}", read.raw);
    assert_eq!(read.body[0]["verdict"]["id"], verdict_id);
    assert_eq!(read.body[0]["contract"]["digest"], contract_digest);
    assert_eq!(read.body[0]["evidence"].as_array().unwrap().len(), 2);
    assert_eq!(
        api.get(&change_path.replace("/head", "/other"), ci)
            .await
            .body,
        json!([])
    );

    // What all three records share comes from the top of the request, and
    // the principal from the token, never the body.
    let (attempt, verdict) = (&r.body["attempt"], &r.body["verdict"]);
    assert_eq!(attempt["thread_id"], "trace-1", "{}", r.raw);
    assert_eq!(attempt["input_artifact_digest"], "sha256:art", "{}", r.raw);
    for record in [
        attempt,
        verdict,
        &r.body["evidence"][0],
        &r.body["evidence"][1],
    ] {
        assert_eq!(principal(record), ("oss-verdict", "ci"), "{record}");
        assert_eq!(record["environment_id"], "env", "{record}");
    }
    for e in r.body["evidence"].as_array().unwrap() {
        assert_eq!(e["attempt_id"], "at-1", "{e}");
        assert_eq!(e["artifact_digest"], "sha256:art", "{e}");
    }
    // It reads back as recorded.
    let stored = api.get(&verdict_in("env"), ci).await;
    assert_eq!(stored.body, r.body["verdict"], "{}", stored.raw);
    let stored = api.get(&format!("/v1/attempts/{org}/at-1"), ci).await;
    assert_eq!(stored.body, r.body["attempt"], "{}", stored.raw);
    let listed = api.get(&evidence_for(cid), ci).await;
    assert_eq!(listed.body.as_array().unwrap().len(), 3, "{}", listed.raw);
    assert_eq!(listed.body[0]["id"], stray_id, "the fail is still stored");

    // The verdict exists: another run of the same files there gets the 409
    // the verdict route gives, and nothing of it is stored.
    let r = api.post("/v1/runs", ci, &run(org, "at-2", "env")).await;
    refused(&r, 409, "conflict", "a run whose verdict exists");
    let again = api
        .post(
            "/v1/verdicts",
            ci,
            &json!({
                "tenant": org, "project": "p", "thread": "x", "version": 1,
                "artifact_digest": "sha256:art", "environment_id": "env", "runner_id": "r",
                "principal_issuer": "i", "principal_subject": "s"
            }),
        )
        .await;
    refused(
        &again,
        409,
        "conflict",
        "the verdict route, for the same verdict",
    );
    let r = api.get(&format!("/v1/attempts/{org}/at-2"), ci).await;
    refused(&r, 404, "not_found", "the refused run's attempt");
    let listed = api.get(&evidence_for(cid), ci).await;
    assert_eq!(listed.body.as_array().unwrap().len(), 3, "{}", listed.raw);

    // A run that fails rejects, on its own evidence; an obligation it has no
    // evidence for is unknown, whatever is stored for the files.
    let mut failing = run(org, "at-3", "env-fail");
    failing["evidence"][1] = piece("b", "cb", "fail");
    let r = api.post("/v1/runs", ci, &failing).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(r.body["verdict"]["decision"], "reject", "{}", r.raw);
    let mut partial = run(org, "at-4", "env-partial");
    partial["evidence"].as_array_mut().unwrap().truncate(1);
    let r = api.post("/v1/runs", ci, &partial).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(
        r.body["verdict"]["decision"], "gather_evidence",
        "{}",
        r.raw
    );
    assert_eq!(r.body["verdict"]["obligations"][1]["state"], "unknown");
    assert_eq!(
        r.body["verdict"]["obligations"][1]["evidence_ids"],
        json!([])
    );

    // A malformed run is a 400 and stores nothing: a record that names what
    // the top of the request already gives, evidence the rules cannot read,
    // an obligation the contract does not have, a contract that is not
    // frozen (404).
    type Edit = fn(&mut Value);
    let bad: [(&str, u16, Edit); 6] = [
        ("an attempt with its own environment", 400, |r| {
            r["attempt"]["environment_id"] = "elsewhere".into()
        }),
        ("an attempt with its own principal", 400, |r| {
            r["attempt"]["principal_subject"] = "someone".into()
        }),
        ("evidence for other files", 400, |r| {
            r["evidence"][0]["artifact_digest"] = "sha256:other".into()
        }),
        ("an unknown result", 400, |r| {
            r["evidence"][1]["observation"]["result"] = "FAIL".into()
        }),
        ("an unknown obligation", 400, |r| {
            r["evidence"][1]["obligation_id"] = "zz".into()
        }),
        ("an unfrozen contract", 404, |r| r["version"] = 2.into()),
    ];
    for (what, status, edit) in bad {
        let mut body = run(org, "at-bad", "env-bad");
        edit(&mut body);
        let r = api.post("/v1/runs", ci, &body).await;
        let code = if status == 404 {
            "not_found"
        } else {
            "bad_request"
        };
        refused(&r, status, code, what);
    }
    let r = api.get(&format!("/v1/attempts/{org}/at-bad"), ci).await;
    refused(&r, 404, "not_found", "a malformed run's attempt");
    let r = api.get(&verdict_in("env-bad"), ci).await;
    refused(&r, 404, "not_found", "a malformed run's verdict");

    // It needs all three operations: lacking any one is a 403 that names it,
    // with nothing stored.
    for op in RUN_OPS {
        let token = without(op);
        let r = api
            .post(
                "/v1/runs",
                Some(&token),
                &run(org, "at-refused", "env-refused"),
            )
            .await;
        refused(&r, 403, "forbidden", op);
        assert!(r.raw.contains(&format!("`{op}`")), "{op}: {}", r.raw);
    }
    // A credential bound to environments records only for them.
    let gate = Some(GATE);
    let r = api
        .post("/v1/runs", gate, &run(org, "at-refused", "env-refused"))
        .await;
    refused(
        &r,
        403,
        "forbidden",
        "a run outside the credential's environments",
    );
    let r = api.get(&format!("/v1/attempts/{org}/at-refused"), ci).await;
    refused(&r, 404, "not_found", "a refused run's attempt");
    let r = api.get(&verdict_in("env-refused"), ci).await;
    refused(&r, 404, "not_found", "a refused run's verdict");
    let r = api
        .post("/v1/runs", gate, &run(org, "at-gate", "gate-env"))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(
        principal(&r.body["verdict"]),
        ("oss-verdict", "gate"),
        "{}",
        r.raw
    );
    let (g1, g2) = (
        r.body["evidence"][0]["id"].as_i64().unwrap(),
        r.body["evidence"][1]["id"].as_i64().unwrap(),
    );

    // The latest piece of evidence per check, however many were recorded.
    let r = api
        .get(
            &format!("/v1/evidence/latest?tenant={org}&contract={cid}"),
            ci,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.raw);
    let latest: Vec<(i64, &str)> = r
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["id"].as_i64().unwrap(),
                e["procedure_id"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(latest, [(g1, "ca"), (g2, "cb")], "{}", r.raw);

    // And per check in one environment, whatever was recorded elsewhere
    // since.
    let latest_in = |env: &'static str| {
        let api = &api;
        async move {
            let path = format!("/v1/evidence/latest?tenant={org}&contract={cid}&environment={env}");
            let r = api.get(&path, ci).await;
            assert_eq!(r.status, 200, "{env}: {}", r.raw);
            let ids: Vec<i64> = r
                .body
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    assert_eq!(e["environment_id"], env, "{}", r.raw);
                    e["id"].as_i64().unwrap()
                })
                .collect();
            ids
        }
    };
    assert_eq!(latest_in("gate-env").await, [g1, g2]);
    assert_eq!(latest_in("env").await, [e1, e2]);
    assert_eq!(latest_in("env-nowhere").await, [] as [i64; 0]);
}

/// `run`, redoing verdict `revises` for `reason`.
fn redo(mut run: Value, revises: impl Into<Value>, reason: &str) -> Value {
    run["redo"] = json!({"revises": revises.into(), "reason": reason});
    run
}

/// Redoing a verdict: a run with `redo` is stored as the next revision of
/// the verdict it names, which must be the newest, and needs `verdict:redo`.
async fn redo_scenario(store: Arc<dyn Store>, org: &str) {
    let api = Api(oss_verdict_server::app_with_credentials(
        store,
        None,
        None,
        credentials(org),
    ));
    let (ci, operator) = (Some(CI), Some(OPERATOR));
    let verdict_in = |env: &str| format!("/v1/verdicts/{org}/p/x/1/sha256:art/{env}");
    let attempt = |id: &str| format!("/v1/attempts/{org}/{id}");
    let r = api.post("/v1/contracts", ci, &contract(org)).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let cid = r.body["contract"]["id"].as_i64().unwrap();
    let revision = |v: &Value| {
        (
            v["revision"].clone(),
            v["revises"].clone(),
            v["redo_reason"].clone(),
        )
    };

    // The first verdict is revision 1, and says so.
    let mut first_run = run(org, "at-1", "env");
    first_run["change"] =
        json!({"project":"sp","thread":"thread","repository":"repo","head":"head"});
    let r = api.post("/v1/runs", ci, &first_run).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let first = r.body["verdict"].clone();
    assert_eq!(
        revision(&first),
        (json!(1), Value::Null, Value::Null),
        "{first}"
    );
    assert_eq!(first["decision"], "accept");
    let v1 = first["id"].as_i64().unwrap();
    // Redoing is its own permission: without it nothing is stored, and the
    // refusal names it. `"redo": null` is no redo.
    let r = api
        .post("/v1/runs", ci, &redo(run(org, "at-ci", "env"), v1, "retry"))
        .await;
    refused(&r, 403, "forbidden", "a redo without verdict:redo");
    assert!(r.raw.contains("`verdict:redo`"), "{}", r.raw);
    assert_eq!(api.get(&attempt("at-ci"), ci).await.status, 404);
    let mut plain = run(org, "at-null", "env-null");
    plain["redo"] = Value::Null;
    let r = api.post("/v1/runs", ci, &plain).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(r.body["verdict"]["revision"], 1, "{}", r.raw);
    // The environments a credential is bound to hold for a redo too.
    let r = api
        .post(
            "/v1/runs",
            Some(GATE_OPERATOR),
            &redo(run(org, "at-bound", "env"), v1, "retry"),
        )
        .await;
    refused(&r, 403, "forbidden", "a redo for another environment");
    assert!(r.raw.contains("`gate-env`"), "{}", r.raw);

    // A redo says which verdict and why.
    for (revises, reason, what) in [
        (json!(v1), "", "an empty reason"),
        (json!(v1), " \t", "a blank reason"),
        (json!(0), "why", "no verdict id"),
        (json!(-1), "why", "a negative verdict id"),
        (json!("1"), "why", "a verdict id that is not a number"),
    ] {
        let r = api
            .post(
                "/v1/runs",
                operator,
                &redo(run(org, "at-bad", "env"), revises, reason),
            )
            .await;
        refused(&r, 400, "bad_request", what);
    }
    let mut bad = run(org, "at-bad", "env");
    bad["redo"] = json!({"revises": v1});
    let r = api.post("/v1/runs", operator, &bad).await;
    refused(&r, 400, "bad_request", "a redo without a reason");
    assert_eq!(api.get(&attempt("at-bad"), ci).await.status, 404);

    // The redo is stored whole as revision 2, by the caller that made it,
    // and is the verdict that counts from then on, though it rejects.
    let mut failing = run(org, "at-2", "env");
    failing["evidence"][0] = piece("a", "ca", "fail");
    failing["change"] = json!({"project":"sp","thread":"thread","repository":"repo","head":"head"});
    let r = api
        .post(
            "/v1/runs",
            operator,
            &redo(failing, v1, "the first pass was a fluke"),
        )
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let second = r.body["verdict"].clone();
    assert_eq!(
        revision(&second),
        (json!(2), json!(v1), json!("the first pass was a fluke")),
        "{second}"
    );
    assert_eq!(second["decision"], "reject");
    let change = api
        .get(
            &format!("/v1/change-verdicts/{org}/sp/thread/repo/head"),
            ci,
        )
        .await;
    assert_eq!(change.body.as_array().unwrap().len(), 1);
    assert_eq!(change.body[0]["verdict"]["id"], second["id"]);
    assert_eq!(change.body[0]["verdict"]["decision"], "reject");
    assert_eq!(principal(&second), ("oss-verdict", "operator"));
    assert_eq!(
        cited(&second),
        format!(
            "a:[{}];b:[{}]",
            r.body["evidence"][0]["id"], r.body["evidence"][1]["id"]
        ),
        "the redo weighs its own evidence only"
    );
    let v2 = second["id"].as_i64().unwrap();
    assert_ne!(v1, v2);
    let r = api.get(&verdict_in("env"), ci).await;
    assert_eq!((r.status, &r.body), (200, &second), "{}", r.raw);
    assert_eq!(api.get(&attempt("at-2"), ci).await.status, 200);

    // A redo of the verdict that was replaced, of another environment's
    // verdict, or where there is none: a 409, and nothing stored. So is a
    // run, or a verdict, without a redo for those files.
    let v_null = api.get(&verdict_in("env-null"), ci).await.body["id"].clone();
    for (body, what) in [
        (
            redo(run(org, "at-stale", "env"), v1, "again"),
            "a stale redo",
        ),
        (
            redo(run(org, "at-stale", "env"), v_null, "again"),
            "a redo naming another environment's verdict",
        ),
        (
            redo(run(org, "at-stale", "env-none"), v2, "again"),
            "a redo where there is no verdict",
        ),
        (run(org, "at-stale", "env"), "a plain run of redone files"),
    ] {
        let r = api.post("/v1/runs", operator, &body).await;
        refused(&r, 409, "conflict", what);
    }
    assert_eq!(api.get(&attempt("at-stale"), ci).await.status, 404);
    let again = json!({
        "tenant": org, "project": "p", "thread": "x", "version": 1,
        "artifact_digest": "sha256:art", "environment_id": "env", "runner_id": "r",
        "principal_issuer": "i", "principal_subject": "s"
    });
    let r = api.post("/v1/verdicts", ci, &again).await;
    refused(&r, 409, "conflict", "a plain verdict for redone files");
    let r = api.get(&verdict_in("env"), ci).await;
    assert_eq!((r.status, &r.body), (200, &second), "{}", r.raw);
    assert_eq!(api.get(&verdict_in("env-none"), ci).await.status, 404);
    let r = api
        .get(&format!("/v1/evidence?tenant={org}&contract={cid}"), ci)
        .await;
    assert_eq!(
        r.body.as_array().unwrap().len(),
        6,
        "three runs' evidence, and no refused run's: {}",
        r.raw
    );

    // The next redo names revision 2, and accepts again.
    let r = api
        .post(
            "/v1/runs",
            operator,
            &redo(run(org, "at-3", "env"), v2, "fixed"),
        )
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let third = &r.body["verdict"];
    assert_eq!(
        revision(third),
        (json!(3), json!(v2), json!("fixed")),
        "{third}"
    );
    assert_eq!(
        api.get(&verdict_in("env"), ci).await.body["decision"],
        "accept"
    );
}

fn unique(name: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{name}-{}-{nanos}", std::process::id())
}

#[tokio::test]
async fn memory_records_a_run_whole() {
    scenario(Arc::new(MemStore::new()), "acme").await;
}

#[tokio::test]
async fn sqlite_records_a_run_whole() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("verdicts.db").display());
    let store = StoreUrl::parse(&url).unwrap().open(true).await.unwrap();
    scenario(store, "acme").await;
}

#[tokio::test]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres_records_a_run_whole() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let store = StoreUrl::parse(&url).unwrap().open(true).await.unwrap();
    // An organization of its own, so runs can share a database.
    scenario(store, &unique("acme")).await;
}

#[tokio::test]
async fn memory_redoes_a_verdict() {
    redo_scenario(Arc::new(MemStore::new()), "acme").await;
}

#[tokio::test]
async fn sqlite_redoes_a_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("verdicts.db").display());
    let store = StoreUrl::parse(&url).unwrap().open(true).await.unwrap();
    redo_scenario(store, "acme").await;
}

#[tokio::test]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres_redoes_a_verdict() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let store = StoreUrl::parse(&url).unwrap().open(true).await.unwrap();
    redo_scenario(store, &unique("acme-redo")).await;
}

/// Without credentials the principal is recorded as given, once, for all
/// three records.
#[tokio::test]
async fn without_credentials_the_principal_is_the_requests() {
    let api = Api(oss_verdict_server::app(Arc::new(MemStore::new())));
    let r = api.post("/v1/contracts", None, &contract("acme")).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let r = api
        .post("/v1/runs", None, &run("acme", "at-1", "env"))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    for record in [
        &r.body["attempt"],
        &r.body["verdict"],
        &r.body["evidence"][0],
    ] {
        assert_eq!(
            principal(record),
            ("forged-issuer", "forged-subject"),
            "{record}"
        );
    }
    // The contract's thread, when the attempt names none.
    let mut plain = run("acme", "at-2", "env-2");
    plain["attempt"] = json!({"id": "at-2"});
    let r = api.post("/v1/runs", None, &plain).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(r.body["attempt"]["thread_id"], "x", "{}", r.raw);
}
