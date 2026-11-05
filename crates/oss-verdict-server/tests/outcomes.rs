//! Outcomes of accepted work: recorded by people, recorded by trace
//! corrections, and counted as the Boomerang Rate.
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::parse_traces;
use oss_verdict_store::{
    ContractKey, FactStore, MemFactStore, MemStore, NewContract, NewVerdict, Store, StoredVerdict,
    VerdictObligationRow,
};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

async fn call(app: &axum::Router, req: Request<Body>) -> (u16, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn get(app: &axum::Router, path: &str) -> (u16, Value) {
    call(app, Request::get(path).body(Body::empty()).unwrap()).await
}

async fn post(app: &axum::Router, key: &str, body: Value) -> (u16, Value) {
    let req = Request::post("/v1/outcomes")
        .header("content-type", "application/json")
        .header("idempotency-key", key)
        .body(Body::from(body.to_string()))
        .unwrap();
    call(app, req).await
}

/// A verdict on contract `project/thread v1` in organization `org`.
async fn verdict(
    s: &MemStore,
    org: &str,
    thread: &str,
    env: &str,
    decision: &str,
) -> StoredVerdict {
    let key = ContractKey {
        tenant: org.into(),
        project: "p".into(),
        thread: thread.into(),
        version: 1,
    };
    let contract = match s.get_contract(&key).await.unwrap() {
        Some(c) => c,
        None => s
            .insert_contract(NewContract {
                key,
                digest: format!("sha256:{org}{thread}"),
                author_model: "m".into(),
                checks: json!([]),
                decision_refs: vec![],
                content_hashes: json!({}),
            })
            .await
            .unwrap(),
    };
    s.insert_verdict(NewVerdict {
        contract_id: contract.id,
        contract_version: 1,
        artifact_digest: "sha256:a".into(),
        environment_id: env.into(),
        evaluator_version: "e1".into(),
        decision: decision.into(),
        accepted_scope: (decision == "accept").then(|| json!({})),
        limitations: vec![],
        next_action: None,
        runner_id: "r".into(),
        tenant_id: org.into(),
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
        obligations: vec![VerdictObligationRow {
            obligation_id: "o".into(),
            state: "supported".into(),
            evidence_ids: vec![],
            reason: None,
        }],
    })
    .await
    .unwrap()
}

fn label(org: &str, verdict_id: i64, label: &str) -> Value {
    json!({"tenant": org, "verdict_id": verdict_id, "label": label, "cites": "D-1",
           "principal_issuer": "i", "principal_subject": "s"})
}

#[tokio::test]
async fn people_label_accepted_work_and_the_rate_counts_it() {
    let s = Arc::new(MemStore::new());
    let a = verdict(&s, "org", "t", "a", "accept").await;
    let b = verdict(&s, "org", "t", "b", "accept").await;
    let r = verdict(&s, "org", "t", "c", "reject").await;
    let app = oss_verdict_server::app(s.clone());

    let (code, body) = post(&app, "k1", label("org", a.id, "boomerang")).await;
    assert_eq!(code, 202, "{body}");
    assert_eq!(
        (body["label"].as_str(), body["source"].as_str()),
        (Some("boomerang"), Some("manual"))
    );
    let (code, _) = post(&app, "k2", label("org", b.id, "clean")).await;
    assert_eq!(code, 202);

    // Only accepted work has outcomes, and only in its own organization.
    for (key, body) in [
        ("k3", label("org", r.id, "boomerang")),
        ("k4", label("elsewhere", a.id, "boomerang")),
        ("k5", label("org", 999, "clean")),
    ] {
        let (code, reply) = post(&app, key, body).await;
        assert_eq!(
            (code, reply["error"]["code"].as_str()),
            (400, Some("bad_request")),
            "{reply}"
        );
    }

    let (code, listed) = get(&app, &format!("/v1/outcomes?tenant=org&verdict={}", a.id)).await;
    assert_eq!(code, 200);
    assert_eq!(listed.as_array().unwrap().len(), 1);

    // Both accepts are labelled, so both are fully observed: one of two came back.
    let (code, rate) = get(&app, "/v1/metrics/boomerang-rate?tenant=org").await;
    assert_eq!(code, 200, "{rate}");
    assert_eq!(
        (rate["observed"].as_i64(), rate["boomerangs"].as_i64()),
        (Some(2), Some(1))
    );
    assert_eq!(rate["rate"].as_f64(), Some(0.5));
    assert_eq!(rate["boomerang_verdict_ids"], json!([a.id]));
    assert_eq!(rate["pending"].as_i64(), Some(0));

    // An organization with no accepts yet has no rate, rather than 0%.
    let (_, rate) = get(&app, "/v1/metrics/boomerang-rate?tenant=empty").await;
    assert_eq!(
        (rate["observed"].as_i64(), rate["rate"].clone()),
        (Some(0), Value::Null)
    );

    for bad in [
        "?tenant=org&last=0",
        "?tenant=org&last=x",
        "?tenant=org&window=7",
        "?last=5",
    ] {
        let (code, _) = get(&app, &format!("/v1/metrics/boomerang-rate{bad}")).await;
        assert_eq!(code, 400, "{bad}");
    }
}

#[tokio::test]
async fn a_trace_correction_after_acceptance_is_a_boomerang_once() {
    let s = Arc::new(MemStore::new());
    let accepted = verdict(&s, "org", "thr_correction", "a", "accept").await;

    // The correction fixture's thread, with its correction moved to after the
    // acceptance above.
    let p = format!(
        "{}/../../fixtures/thread_correction_day3.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut spans =
        parse_traces(&serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()).unwrap();
    let later = accepted.issued_at.timestamp_nanos_opt().unwrap() + 1_000_000_000;
    for e in spans.iter_mut().flat_map(|s| s.events.iter_mut()) {
        if e.event_name == "supabuild.correction" {
            e.time_unix_nano = later;
        }
    }
    let facts = MemFactStore::new();
    ingest(&facts, &spans).await.unwrap();

    let link = oss_verdict_server::outcomes::link_corrections;
    assert_eq!(link(s.as_ref(), &facts as &dyn FactStore).await.unwrap(), 1);
    assert_eq!(
        link(s.as_ref(), &facts as &dyn FactStore).await.unwrap(),
        0,
        "recorded once"
    );

    let outcomes = s.outcomes_for_verdict("org", accepted.id).await.unwrap();
    assert_eq!(outcomes.len(), 1);
    let o = &outcomes[0].outcome;
    assert_eq!(
        (o.label, o.source, o.cites.as_deref()),
        (
            oss_verdict_store::OutcomeLabel::Boomerang,
            oss_verdict_store::OutcomeSource::Trace,
            Some("D-022")
        )
    );

    // A correction from before anything was accepted on its thread links to nothing.
    let s2 = Arc::new(MemStore::new());
    let _ = verdict(&s2, "org", "thr_correction", "a", "accept").await;
    let early = MemFactStore::new();
    let mut spans = spans.clone();
    for e in spans.iter_mut().flat_map(|s| s.events.iter_mut()) {
        e.time_unix_nano = 1;
    }
    ingest(&early, &spans).await.unwrap();
    assert_eq!(
        link(s2.as_ref(), &early as &dyn FactStore).await.unwrap(),
        0
    );
}
