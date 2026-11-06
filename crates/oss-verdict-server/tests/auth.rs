//! Authentication at the API: every route but `/health` needs a known bearer
//! token (401 otherwise) whose credential allows the route's operation in the
//! organization the request names (403 otherwise), and nothing is stored or
//! read for a refused request. Writes record the credential's caller as the
//! principal, whatever the body says, and Idempotency-Keys are per
//! credential. A credential bound to environments writes attempts, evidence
//! and verdicts only for them. The same scenario runs on the in-memory store
//! and on Postgres.

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_schema::verdict::EVALUATOR_VERSION;
use oss_verdict_server::auth::Credentials;
use oss_verdict_store::{ContractKey, EvidenceFilter, MemStore, Store};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tower::ServiceExt;

/// Can do everything in the organization.
const CI: &str = "ovt_ci-token-0000000000000000000000000000000001";
/// A second credential of the same caller, as while rotating its token.
const CI_ROTATED: &str = "ovt_ci-token-0000000000000000000000000000000002";
/// Can do everything in the organization, but writes only for `gate-env`.
const GATE: &str = "ovt_gate-token-00000000000000000000000000000001";
/// May only read.
const READER: &str = "ovt_reader-token-00000000000000000000000000001";
/// May do everything, in another organization.
const INTRUDER: &str = "ovt_intruder-token-000000000000000000000000001";
/// Not in the credentials.
const UNKNOWN: &str = "ovt_unknown-token-0000000000000000000000000001";

const OPS: [&str; 7] = [
    "read",
    "traces:read",
    "contract:freeze",
    "attempt:write",
    "evidence:write",
    "verdict:issue",
    "outcome:write",
];

/// A token whose credential allows only `op`.
fn only(op: &str) -> String {
    format!("ovt_only-{op}-token-00000000000000000000000000001")
}

fn sha(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn credentials(org: &str, other: &str) -> Credentials {
    let grant = |caller: &str, tenant: &str, token: &str, ops: &[&str]| {
        json!({"caller_id": caller, "tenant_id": tenant, "token_sha256": sha(token),
               "allowed_operations": ops})
    };
    let mut gate = grant("gate", org, GATE, &OPS);
    gate["environments"] = json!(["gate-env"]);
    let mut all = vec![
        grant("ci", org, CI, &OPS),
        grant("ci", org, CI_ROTATED, &OPS),
        gate,
        grant("reader", org, READER, &["read"]),
        grant("intruder", other, INTRUDER, &OPS),
    ];
    for op in OPS {
        all.push(grant(&format!("only-{op}"), org, &only(op), &[op]));
    }
    Credentials::parse(&Value::Array(all).to_string()).unwrap()
}

struct Reply {
    status: u16,
    body: Value,
    raw: String,
}

struct Api {
    app: axum::Router,
    /// Every reply's headers and body, to check that no token is in any.
    seen: std::sync::Mutex<String>,
}

impl Api {
    async fn send(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        key: Option<&str>,
        body: Option<&Value>,
    ) -> Reply {
        let mut b = Request::builder().method(method).uri(path);
        if let Some(t) = token {
            b = b.header("authorization", format!("Bearer {t}"));
        }
        if let Some(k) = key {
            b = b.header("idempotency-key", k);
        }
        let req = match body {
            Some(v) => b
                .header("content-type", "application/json")
                .body(Body::from(v.to_string()))
                .unwrap(),
            None => b.body(Body::empty()).unwrap(),
        };
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status().as_u16();
        let headers = format!("{:?}", res.headers());
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let raw = String::from_utf8_lossy(&bytes).into_owned();
        let mut seen = self.seen.lock().unwrap();
        seen.push_str(&headers);
        seen.push_str(&raw);
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            raw,
        }
    }

    async fn get(&self, path: &str, token: Option<&str>) -> Reply {
        self.send("GET", path, token, None, None).await
    }

    async fn post(&self, path: &str, token: Option<&str>, key: &str, body: &Value) -> Reply {
        self.send("POST", path, token, Some(key), Some(body)).await
    }
}

fn contract(org: &str, version: u32) -> Value {
    json!({
        "tenant": org, "project": "p", "thread": "x", "version": version,
        "checks": [],
        "obligations": [{
            "id": "o1", "claim": "outcome holds", "kind": "outcome", "mandatory": true,
            "applicability": "always", "scope": "s",
            "evidence_requirement": {"producer": "chk", "required_coverage": "all"},
            "acceptance_rule": "pass", "falsifier": "fail", "limitations": "l",
            "origin": "explicit_user_requirement"
        }],
        "decision_refs": [], "content_hashes": {},
        "author_model": "m"
    })
}

fn attempt(org: &str, id: &str, contract_id: i64) -> Value {
    json!({
        "id": id, "thread_id": "t", "contract_id": contract_id,
        "tenant_id": org, "project_id": "p",
        "principal_issuer": "forged-issuer", "principal_subject": "forged-subject",
        "environment_id": "env"
    })
}

fn evidence(org: &str, contract_id: i64, attempt_id: &str) -> Value {
    json!({
        "contract_id": contract_id, "obligation_id": "o1", "attempt_id": attempt_id,
        "artifact_digest": "sha256:art", "environment_id": "env", "procedure_id": "chk",
        "tenant_id": org, "principal_issuer": "forged-issuer",
        "principal_subject": "forged-subject",
        "observation": {"result": "pass"}, "collection_status": "complete",
        "artifact_match": true
    })
}

fn verdict(org: &str, env: &str) -> Value {
    json!({
        "tenant": org, "project": "p", "thread": "x", "version": 1,
        "artifact_digest": "sha256:art", "environment_id": env, "runner_id": "r",
        "principal_issuer": "forged-issuer", "principal_subject": "forged-subject"
    })
}

/// No principal at all: the credential's is recorded.
fn outcome(org: &str, verdict_id: i64) -> Value {
    json!({"tenant": org, "verdict_id": verdict_id, "label": "boomerang"})
}

fn principal(record: &Value) -> (&str, &str) {
    (
        record["principal_issuer"].as_str().unwrap_or("?"),
        record["principal_subject"].as_str().unwrap_or("?"),
    )
}

/// A refusal in the service's error envelope.
fn refused(r: &Reply, status: u16, code: &str, what: &str) {
    assert_eq!(r.status, status, "{what}: {}", r.raw);
    assert_eq!(r.body["error"]["code"], code, "{what}: {}", r.raw);
    assert!(
        r.body["error"]["request_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "{what}: {}",
        r.raw
    );
}

async fn scenario(store: Arc<dyn Store>, org: &str, other: &str) {
    let api = Api {
        app: oss_verdict_server::app_with_credentials(
            store.clone(),
            None,
            None,
            credentials(org, other),
        ),
        seen: Default::default(),
    };
    let ci = Some(CI);
    let reader = Some(READER);

    // /health is open.
    let r = api.get("/health", None).await;
    assert_eq!(r.status, 200, "{}", r.raw);

    // The work, with the CI token. Every write records the credential's
    // caller, whatever principal the body gives, or none.
    let r = api
        .post("/v1/contracts", ci, "k-freeze", &contract(org, 1))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let cid = r.body["contract"]["id"].as_i64().unwrap();
    let r = api
        .post("/v1/attempts", ci, "k-att", &attempt(org, "a1", cid))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(principal(&r.body), ("oss-verdict", "ci"), "{}", r.raw);
    let r = api
        .post("/v1/evidence", ci, "k-ev", &evidence(org, cid, "a1"))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(principal(&r.body), ("oss-verdict", "ci"), "{}", r.raw);
    let r = api
        .post("/v1/verdicts", ci, "k-v", &verdict(org, "env"))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(r.body["decision"], "accept", "{}", r.raw);
    assert_eq!(principal(&r.body), ("oss-verdict", "ci"), "{}", r.raw);
    let vid = r.body["id"].as_i64().unwrap();
    let r = api
        .post("/v1/outcomes", ci, "k-out", &outcome(org, vid))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(principal(&r.body), ("oss-verdict", "ci"), "{}", r.raw);

    // Read back with a read-only token: the stored principal is the caller's.
    let r = api.get(&format!("/v1/attempts/{org}/a1"), reader).await;
    assert_eq!(r.status, 200, "{}", r.raw);
    assert_eq!(principal(&r.body), ("oss-verdict", "ci"), "{}", r.raw);
    let r = api
        .get(&format!("/v1/evidence?tenant={org}&contract={cid}"), reader)
        .await;
    assert_eq!(r.status, 200, "{}", r.raw);
    assert_eq!(principal(&r.body[0]), ("oss-verdict", "ci"), "{}", r.raw);
    let r = api
        .get(&format!("/v1/outcomes?tenant={org}&verdict={vid}"), reader)
        .await;
    assert_eq!(r.status, 200, "{}", r.raw);
    assert_eq!(principal(&r.body[0]), ("oss-verdict", "ci"), "{}", r.raw);
    let stored = store
        .get_verdict_by_id(org, vid)
        .await
        .unwrap()
        .expect("the verdict is stored");
    assert_eq!(
        (
            stored.verdict.principal_issuer.as_str(),
            stored.verdict.principal_subject.as_str()
        ),
        ("oss-verdict", "ci")
    );

    // Every read route: open to `read` in the organization, 401 without a
    // known token, 403 to a credential without `read` or for another
    // organization.
    let reads = [
        format!("/v1/contracts/{org}/p/x/1"),
        format!("/v1/attempts/{org}/a1"),
        format!("/v1/evidence?tenant={org}&contract={cid}"),
        format!("/v1/verdicts?tenant={org}&decision_ref=D-1"),
        format!("/v1/verdicts/{org}/p/x/1/sha256:art/env"),
        format!("/v1/outcomes?tenant={org}&verdict={vid}"),
        format!("/v1/metrics/boomerang-rate?tenant={org}"),
    ];
    for path in &reads {
        let r = api.get(path, reader).await;
        assert_eq!(r.status, 200, "{path}: {}", r.raw);
        refused(&api.get(path, None).await, 401, "unauthorized", path);
        refused(
            &api.get(path, Some(UNKNOWN)).await,
            401,
            "unauthorized",
            path,
        );
        for op in &OPS[1..] {
            let r = api.get(path, Some(&only(op))).await;
            refused(&r, 403, "forbidden", &format!("{path} with only {op}"));
            assert!(r.raw.contains("`read`"), "{path}: {}", r.raw);
        }
        let r = api.get(path, Some(INTRUDER)).await;
        refused(&r, 403, "forbidden", &format!("{path} from {other}"));
        assert!(
            !r.raw.contains("\"id\""),
            "{path}: a record leaked: {}",
            r.raw
        );
    }
    // The organization is read wherever the request names it, decoded as
    // the route decodes it.
    let encoded = other.replace('-', "%2D");
    for path in [
        format!("/v1/attempts/{encoded}/a1"),
        format!("/v1/evidence?tenant={org}&tenant={other}&contract={cid}"),
        format!("/v1/evidence?tenant={encoded}&contract={cid}"),
    ] {
        refused(&api.get(&path, reader).await, 403, "forbidden", &path);
    }
    // A route that is scoped to an organization must name one.
    let r = api
        .get(&format!("/v1/evidence?contract={cid}"), reader)
        .await;
    refused(&r, 400, "bad_request", "no tenant");
    assert!(r.raw.contains("`tenant` is required"), "{}", r.raw);

    // Traces carry no organization: their routes need `traces:read`, which
    // `read` does not include.
    for path in ["/v1/traces/status", "/v1/traces/threads/t"] {
        let r = api.get(path, Some(&only("traces:read"))).await;
        assert_eq!(
            r.body["error"]["code"], "traces_not_kept",
            "{path}: {}",
            r.raw
        );
        refused(&api.get(path, None).await, 401, "unauthorized", path);
        let r = api.get(path, reader).await;
        refused(&r, 403, "forbidden", &format!("{path} with read"));
        assert!(r.raw.contains("`traces:read`"), "{path}: {}", r.raw);
    }

    // Any known token may ask who it is.
    let r = api.get("/v1/whoami", Some(&only("outcome:write"))).await;
    assert_eq!(r.status, 200, "{}", r.raw);
    assert_eq!(r.body["caller_id"], "only-outcome:write", "{}", r.raw);
    assert_eq!(r.body["tenant_id"], org, "{}", r.raw);
    assert_eq!(r.body["allowed_operations"], json!(["outcome:write"]));
    assert_eq!(r.body["environments"], Value::Null, "{}", r.raw);
    let r = api.get("/v1/whoami", Some(GATE)).await;
    assert_eq!(r.body["environments"], json!(["gate-env"]), "{}", r.raw);
    assert_eq!(r.body["allowed_operations"], json!(OPS), "{}", r.raw);
    refused(
        &api.get("/v1/whoami", None).await,
        401,
        "unauthorized",
        "whoami",
    );
    let r = api.get("/v1/whoami", Some(UNKNOWN)).await;
    refused(&r, 401, "unauthorized", "whoami");

    // Something that is not a token is refused before any credential is
    // tried, as is a token without its prefix.
    let path = format!("/v1/metrics/boomerang-rate?tenant={org}");
    for (token, says) in [
        (CI.trim_start_matches("ovt_"), "starts with `ovt_`"),
        ("ovt_short", "32 to 4096 bytes"),
    ] {
        let r = api.get(&path, Some(token)).await;
        refused(&r, 401, "unauthorized", token);
        assert!(r.raw.contains("malformed token"), "{}", r.raw);
        assert!(r.raw.contains(says), "{}", r.raw);
    }

    // Every write: refused without a known token, without its operation,
    // and for another organization, storing nothing. A refused request does
    // not burn its Idempotency-Key.
    let writes: [(&str, &str, Value); 5] = [
        ("/v1/contracts", "contract:freeze", contract(org, 2)),
        (
            "/v1/attempts",
            "attempt:write",
            attempt(org, "a-refused", cid),
        ),
        ("/v1/evidence", "evidence:write", evidence(org, cid, "a1")),
        ("/v1/verdicts", "verdict:issue", verdict(org, "env-refused")),
        ("/v1/outcomes", "outcome:write", outcome(org, vid)),
    ];
    let other_ops = |own: &str| {
        OPS.iter()
            .filter(|o| **o != own)
            .map(|o| only(o))
            .collect::<Vec<_>>()
    };
    for (path, op, body) in &writes {
        let key = format!("k-refused-{op}");
        refused(
            &api.post(path, None, &key, body).await,
            401,
            "unauthorized",
            path,
        );
        let r = api.post(path, Some(UNKNOWN), &key, body).await;
        refused(&r, 401, "unauthorized", path);
        assert!(r.raw.contains("unknown token"), "{path}: {}", r.raw);
        assert!(r.raw.contains("token_sha256"), "{path}: {}", r.raw);
        for token in other_ops(op) {
            let r = api.post(path, Some(&token), &key, body).await;
            refused(&r, 403, "forbidden", &format!("{path} with {token}"));
            assert!(r.raw.contains(&format!("`{op}`")), "{path}: {}", r.raw);
        }
        // Naming another organization, by the credential for it or not.
        let mut elsewhere = body.clone();
        for k in ["tenant", "tenant_id"] {
            if elsewhere.get(k).is_some() {
                elsewhere[k] = other.into();
            }
        }
        let r = api.post(path, Some(INTRUDER), &key, body).await;
        refused(&r, 403, "forbidden", &format!("{path} from {other}"));
        let r = api.post(path, ci, &key, &elsewhere).await;
        refused(&r, 403, "forbidden", &format!("{path} for {other}"));
        // It names what was sent, what to send, and how.
        for says in [format!("`{other}`"), format!("`{org}`"), "--tenant".into()] {
            assert!(r.raw.contains(&says), "{path}: no {says} in {}", r.raw);
        }
    }
    // Both spellings of the organization must be the credential's.
    let mut both = attempt(org, "a-both", cid);
    both["tenant"] = org.into();
    both["tenant_id"] = other.into();
    let r = api.post("/v1/attempts", ci, "k-both", &both).await;
    refused(&r, 403, "forbidden", "tenant and tenant_id");
    let mut typed = attempt(org, "a-typed", cid);
    typed["tenant"] = json!(7);
    refused(
        &api.post("/v1/attempts", ci, "k-typed", &typed).await,
        400,
        "bad_request",
        "a tenant that is not a string",
    );

    // A credential bound to environments writes attempts, evidence and
    // verdicts only for them.
    let gate = Some(GATE);
    let mut no_env = attempt(org, "a-gate-none", cid);
    no_env.as_object_mut().unwrap().remove("environment_id");
    let mut elsewhere_evidence = evidence(org, cid, "a1");
    elsewhere_evidence["artifact_digest"] = "sha256:gate-elsewhere".into();
    let bound_refusals: [(&str, Value, &str); 4] = [
        ("/v1/attempts", no_env, "an attempt for no environment"),
        (
            "/v1/attempts",
            attempt(org, "a-gate-elsewhere", cid),
            "an attempt for env",
        ),
        ("/v1/evidence", elsewhere_evidence, "evidence for env"),
        (
            "/v1/verdicts",
            verdict(org, "env-gate-refused"),
            "a verdict for env-gate-refused",
        ),
    ];
    for (path, body, what) in &bound_refusals {
        let r = api.post(path, gate, &format!("k-gate-{what}"), body).await;
        refused(&r, 403, "forbidden", what);
        assert!(r.raw.contains("`gate-env`"), "{what}: {}", r.raw);
    }

    // Nothing refused was stored, in either organization.
    for tenant in [org, other] {
        let key = |version| ContractKey {
            tenant: tenant.into(),
            project: "p".into(),
            thread: "x".into(),
            version,
        };
        assert!(store.get_contract(&key(2)).await.unwrap().is_none());
        for id in [
            "a-refused",
            "a-both",
            "a-typed",
            "a-gate-none",
            "a-gate-elsewhere",
        ] {
            assert!(
                store.get_attempt(tenant, id).await.unwrap().is_none(),
                "{id}"
            );
        }
        for env in ["env-refused", "env-gate-refused"] {
            assert!(store
                .get_verdict(&key(1), "sha256:art", env, EVALUATOR_VERSION)
                .await
                .unwrap()
                .is_none());
        }
    }
    assert!(store
        .get_contract(&ContractKey {
            tenant: other.into(),
            project: "p".into(),
            thread: "x".into(),
            version: 1
        })
        .await
        .unwrap()
        .is_none());
    let filter = EvidenceFilter {
        tenant_id: org.into(),
        contract_id: cid,
        obligation_id: None,
        artifact_digest: None,
    };
    assert_eq!(store.query_evidence(&filter).await.unwrap().len(), 1);
    assert_eq!(store.outcomes_for_verdict(org, vid).await.unwrap().len(), 1);

    // The bound credential writes for its own environment, and is not
    // limited where a write binds no environment.
    let mut here = attempt(org, "a-gate", cid);
    here["environment_id"] = "gate-env".into();
    let r = api.post("/v1/attempts", gate, "k-gate-ok", &here).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(principal(&r.body), ("oss-verdict", "gate"), "{}", r.raw);
    let r = api
        .post("/v1/verdicts", gate, "k-gate-v", &verdict(org, "gate-env"))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let r = api
        .post("/v1/outcomes", gate, "k-gate-out", &outcome(org, vid))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);

    // The refused keys still work for the right caller.
    let (path, _, body) = &writes[1];
    let r = api.post(path, ci, "k-refused-attempt:write", body).await;
    assert_eq!(r.status, 202, "{}", r.raw);

    // Idempotency-Keys are per credential: another credential's key, even
    // one of the same caller, neither replays its request nor blocks a
    // different one.
    let mine = attempt(org, "a-mine", cid);
    let r = api.post("/v1/attempts", ci, "k-shared", &mine).await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let r = api.post("/v1/attempts", ci, "k-shared", &mine).await;
    assert_eq!(r.status, 200, "the same credential replays: {}", r.raw);
    let rotated = Some(CI_ROTATED);
    let r = api.post("/v1/attempts", rotated, "k-shared", &mine).await;
    assert_ne!(
        r.status, 200,
        "replayed another credential's write: {}",
        r.raw
    );
    assert_ne!(r.body["replayed"], true, "{}", r.raw);
    let theirs = attempt(org, "a-theirs", cid);
    let r = api.post("/v1/attempts", rotated, "k-shared", &theirs).await;
    assert_eq!(
        r.status, 202,
        "blocked by another credential's key: {}",
        r.raw
    );
    assert_eq!(principal(&r.body), ("oss-verdict", "ci"), "{}", r.raw);

    // No token is in any reply.
    let seen = api.seen.lock().unwrap();
    let mut tokens = vec![CI, CI_ROTATED, GATE, READER, INTRUDER, UNKNOWN];
    let onlies: Vec<String> = OPS.iter().map(|o| only(o)).collect();
    tokens.extend(onlies.iter().map(String::as_str));
    for t in tokens {
        assert!(!seen.contains(t), "a token is in a reply");
    }
}

#[tokio::test]
async fn memory_store_refuses_and_records_the_caller() {
    scenario(Arc::new(MemStore::new()), "acme", "other-org").await;
}

#[tokio::test]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres_refuses_and_records_the_caller() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let (store, _) = oss_verdict_store::StoreUrl::parse(&url)
        .unwrap()
        .open_with_facts(true)
        .await
        .unwrap();
    // Organizations of its own, so runs can share a database.
    let run = format!(
        "{}{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    scenario(store, &format!("acme-{run}"), &format!("other-{run}")).await;
}

/// Without credentials the router is today's: no token needed, and the
/// principal is recorded as given, unless it poses as a credential's.
#[tokio::test]
async fn the_library_app_needs_no_token() {
    let app = Api {
        app: oss_verdict_server::app(Arc::new(MemStore::new())),
        seen: Default::default(),
    };
    let r = app
        .post("/v1/contracts", None, "k", &contract("acme", 1))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    let cid = r.body["contract"]["id"].as_i64().unwrap();
    let r = app
        .post("/v1/attempts", None, "k", &attempt("acme", "a1", cid))
        .await;
    assert_eq!(r.status, 202, "{}", r.raw);
    assert_eq!(principal(&r.body), ("forged-issuer", "forged-subject"));

    let mut posing = attempt("acme", "a2", cid);
    posing["principal_issuer"] = "oss-verdict".into();
    let r = app.post("/v1/attempts", None, "k2", &posing).await;
    refused(
        &r,
        400,
        "bad_request",
        "issuer oss-verdict without credentials",
    );
    assert!(r.raw.contains("`oss-verdict`"), "{}", r.raw);
    let r = app.get("/v1/whoami", None).await;
    refused(&r, 404, "not_found", "whoami without credentials");
}
