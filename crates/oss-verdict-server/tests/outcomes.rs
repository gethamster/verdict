//! Outcomes of accepted work: recorded by people, recorded by trace
//! corrections, and counted as the Boomerang Rate.
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_server::outcomes::Linker;
use oss_verdict_store::fact::ingest;
use oss_verdict_store::otlp::parse_traces;
use oss_verdict_store::FactStore;
use oss_verdict_store::{
    ContractKey, MemFactStore, MemStore, NewArtifact, NewAttempt, NewContract, NewEvidence,
    NewVerdict, Store, StoredVerdict, VerdictObligationRow,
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

/// A verdict on contract `p/main v1` in organization `org`, for the files
/// `digest`.
async fn verdict(
    s: &dyn Store,
    org: &str,
    digest: &str,
    env: &str,
    decision: &str,
) -> StoredVerdict {
    let key = ContractKey {
        tenant: org.into(),
        project: "p".into(),
        thread: "main".into(),
        version: 1,
    };
    let contract = match s.get_contract(&key).await.unwrap() {
        Some(c) => c,
        None => s
            .insert_contract(NewContract {
                key,
                digest: format!("sha256:{org}"),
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
        artifact_digest: digest.into(),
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

/// An attempt recorded on trace thread `thread` that gave evidence for `v`'s
/// files, as `oss-verdict run --trace-thread` records it.
async fn attempt_on(s: &dyn Store, v: &StoredVerdict, thread: &str) {
    let org = v.verdict.tenant_id.clone();
    let id = format!("at-{thread}-{}", v.id);
    s.insert_attempt(NewAttempt {
        id: id.clone(),
        thread_id: thread.into(),
        contract_id: v.verdict.contract_id,
        tenant_id: org.clone(),
        project_id: "p".into(),
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
        model_provider: None,
        model_version: None,
        generation_settings: None,
        toolset_version: None,
        shim_policy_version: None,
        active_shims: vec![],
        environment_id: Some(v.verdict.environment_id.clone()),
        input_artifact_digest: Some(v.verdict.artifact_digest.clone()),
        budget: None,
    })
    .await
    .unwrap();
    s.attach_evidence(
        NewArtifact {
            artifact_digest: v.verdict.artifact_digest.clone(),
            kind: "git_tree".into(),
            reference: None,
            thread_id: thread.into(),
            tenant_id: org.clone(),
            principal_issuer: "i".into(),
            principal_subject: "s".into(),
        },
        NewEvidence {
            contract_id: v.verdict.contract_id,
            obligation_id: "o".into(),
            attempt_id: id,
            artifact_digest: v.verdict.artifact_digest.clone(),
            environment_id: Some(v.verdict.environment_id.clone()),
            procedure_id: Some("c".into()),
            procedure_version: Some("1".into()),
            producer_identity: Some("runner".into()),
            tenant_id: org,
            principal_issuer: "i".into(),
            principal_subject: "s".into(),
            check_run_id: None,
            observation: json!({"result": "pass"}),
            limitations: vec![],
            collection_status: "complete".into(),
            artifact_match: true,
        },
    )
    .await
    .unwrap();
}

fn label(org: &str, verdict_id: i64, label: &str) -> Value {
    json!({"tenant": org, "verdict_id": verdict_id, "label": label, "cites": "D-1",
           "principal_issuer": "i", "principal_subject": "s"})
}

#[tokio::test]
async fn only_a_distinct_later_acceptance_can_identify_a_repair() {
    let s = Arc::new(MemStore::new());
    let first = verdict(s.as_ref(), "org", "a", "linux", "accept").await;
    let other = verdict(s.as_ref(), "org", "a", "mac", "accept").await;
    let rejected = verdict(s.as_ref(), "org", "b", "linux", "reject").await;
    let foreign = verdict(s.as_ref(), "other", "b", "linux", "accept").await;
    let fixed = verdict(s.as_ref(), "org", "c", "linux", "accept").await;
    let app = oss_verdict_server::app(s.clone());
    let link = |prior, fix| {
        let mut v = label("org", prior, "boomerang");
        v["cites"] = Value::Null;
        v["corrected_by"] = json!(fix);
        v
    };
    for (key, id, want) in [
        ("self", first.id, 400),
        ("same", other.id, 400),
        ("failed", rejected.id, 400),
        ("foreign", foreign.id, 404),
    ] {
        assert_eq!(post(&app, key, link(first.id, id)).await.0, want);
    }
    assert_eq!(post(&app, "reverse", link(fixed.id, first.id)).await.0, 400);
    let mut invalid = link(first.id, fixed.id);
    invalid["label"] = json!("clean");
    assert_eq!(post(&app, "clean", invalid).await.0, 400);
    assert!(s
        .outcomes_for_verdict("org", first.id)
        .await
        .unwrap()
        .is_empty());
    let (code, entry) = post(&app, "repair", link(first.id, fixed.id)).await;
    assert_eq!(code, 202, "{entry}");
    assert_eq!(entry["cites"], format!("verdict:{}", fixed.id));
    assert_eq!(post(&app, "repair", link(first.id, fixed.id)).await.0, 200);
    let (_, same) = post(&app, "another-key", link(first.id, fixed.id)).await;
    assert_eq!(entry["id"], same["id"]);
    let (_, rate) = get(&app, "/v1/metrics/boomerang-rate?tenant=org&window_days=30").await;
    assert_eq!(
        rate["history"],
        json!({"reports":1,"corrected_acceptances":1,"manual":1,"trace":0})
    );
    assert_eq!(rate["follow_up"]["coverage"], Value::Null);
    assert_eq!(
        s.outcomes_for_verdict("org", first.id).await.unwrap().len(),
        1
    );
}

#[tokio::test]
async fn people_label_accepted_work_and_the_rate_counts_it() {
    let s = Arc::new(MemStore::new());
    let a = verdict(s.as_ref(), "org", "sha256:a", "linux", "accept").await;
    // The same files accepted on another machine: the same piece of work.
    let a_mac = verdict(s.as_ref(), "org", "sha256:a", "mac", "accept").await;
    let b = verdict(s.as_ref(), "org", "sha256:b", "linux", "accept").await;
    let r = verdict(s.as_ref(), "org", "sha256:c", "linux", "reject").await;
    let app = oss_verdict_server::app(s.clone());

    let (code, body) = post(&app, "k1", label("org", a_mac.id, "boomerang")).await;
    assert_eq!(code, 202, "{body}");
    assert_eq!(
        (body["label"].as_str(), body["source"].as_str()),
        (Some("boomerang"), Some("manual"))
    );
    let (code, _) = post(&app, "k2", label("org", b.id, "clean")).await;
    assert_eq!(code, 202);

    // Only accepted work has outcomes, and only in its own organization.
    for (key, body, status, code) in [
        ("k3", label("org", r.id, "boomerang"), 400, "bad_request"),
        (
            "k4",
            label("elsewhere", a.id, "boomerang"),
            404,
            "not_found",
        ),
        ("k5", label("org", 999, "clean"), 404, "not_found"),
        ("k6", label(" ", a.id, "clean"), 400, "bad_request"),
    ] {
        let (got, reply) = post(&app, key, body).await;
        assert_eq!(
            (got, reply["error"]["code"].as_str()),
            (status, Some(code)),
            "{reply}"
        );
    }

    let (code, listed) = get(
        &app,
        &format!("/v1/outcomes?tenant=org&verdict={}", a_mac.id),
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    let (code, _) = get(&app, "/v1/outcomes?tenant=org&verdict=999").await;
    assert_eq!(code, 404, "a verdict the organization does not have");

    // Inside the window nothing counts yet, though one piece already came back.
    let (code, rate) = get(&app, "/v1/metrics/boomerang-rate?tenant=org").await;
    assert_eq!(code, 200, "{rate}");
    assert_eq!(
        (
            rate["observed"].as_i64(),
            rate["pending"].as_i64(),
            rate["came_back"].as_i64()
        ),
        (Some(0), Some(2), Some(1))
    );
    assert_eq!(rate["rate"], Value::Null);
    assert_eq!(
        rate["traces_linked"],
        json!(false),
        "this service reads no traces"
    );

    let (_, now) = get(&app, "/v1/metrics/boomerang-rate?tenant=org&window_days=30").await;
    assert!(now["rate"].is_null());
    let live = &now["so_far"];
    assert_eq!(live["accepted"], 2);
    assert_eq!(live["checked_clean"], 1);
    assert_eq!(live["unknown"], 0);
    assert_eq!(live["corrected_per_10000"], 5000.0);
    assert_eq!(live["coverage"], 1.0);
    assert_eq!(live["boomerang_verdict_ids"], json!([a_mac.id]));
    let (_, last) = get(&app, "/v1/metrics/boomerang-rate?tenant=org&last=1").await;
    assert_eq!(last["so_far"]["accepted"], 1);
    assert_eq!(last["so_far"]["rate"], 0.0);
    assert_eq!(last["pending"], 2);

    // Once the window has passed: two pieces of work, one came back. The two
    // machines' accepts of the same files count once.
    let (_, rate) = get(&app, "/v1/metrics/boomerang-rate?tenant=org&window_days=0").await;
    assert_eq!(
        (rate["observed"].as_i64(), rate["boomerangs"].as_i64()),
        (Some(2), Some(1)),
        "{rate}"
    );
    assert_eq!(rate["rate"].as_f64(), Some(0.5));
    assert_eq!(
        rate["follow_up"],
        json!({"corrected":1,"held":1,"unknown":0,"coverage":1.0,"lower":0.5,"upper":0.5})
    );
    assert_eq!(
        rate["boomerang_verdict_ids"],
        json!([a_mac.id]),
        "the verdict that carries the boomerang"
    );
    assert_eq!(rate["pending"].as_i64(), Some(0));
    let (_, rate) = get(
        &app,
        "/v1/metrics/boomerang-rate?tenant=org&window_days=0&last=1",
    )
    .await;
    assert_eq!(
        (
            rate["observed"].as_i64(),
            rate["boomerang_verdict_ids"].clone()
        ),
        (Some(1), json!([])),
        "the newest piece of work, which held: {rate}"
    );

    // An organization with no accepts yet has no rate, rather than 0%.
    let (_, rate) = get(
        &app,
        "/v1/metrics/boomerang-rate?tenant=empty&window_days=0",
    )
    .await;
    assert_eq!(
        (rate["observed"].as_i64(), rate["rate"].clone()),
        (Some(0), Value::Null)
    );

    assert_eq!(rate["so_far"]["accepted"], 0);
    for field in [
        "rate",
        "coverage",
        "age_seconds",
        "corrected_per_10000",
        "clean_after_seconds",
        "corrected_after_seconds",
    ] {
        assert!(rate["so_far"][field].is_null());
    }

    for bad in [
        "?tenant=org&last=0",
        "?tenant=org&last=x",
        "?tenant=org&window=7",
        "?tenant=org&window_days=3651",
        "?last=5",
    ] {
        let (code, _) = get(&app, &format!("/v1/metrics/boomerang-rate{bad}")).await;
        assert_eq!(code, 400, "{bad}");
    }
}

/// The correction fixture's spans, with every correction at `at_nanos`.
fn correction_at(at_nanos: i64) -> Vec<oss_verdict_store::otlp::RawSpan> {
    let p = format!(
        "{}/../../fixtures/thread_correction_day3.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut spans =
        parse_traces(&serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()).unwrap();
    for e in spans.iter_mut().flat_map(|s| s.events.iter_mut()) {
        if e.event_name == "verdict.correction" {
            e.time_unix_nano = at_nanos;
        }
    }
    spans
}

/// The fixture's trace thread.
const THREAD: &str = "thr_correction";

#[tokio::test]
async fn a_trace_correction_after_acceptance_is_a_boomerang_once() {
    let s = Arc::new(MemStore::new());
    let accepted = verdict(s.as_ref(), "org", "sha256:a", "linux", "accept").await;
    attempt_on(s.as_ref(), &accepted, THREAD).await;
    let facts = MemFactStore::new();
    let later = accepted.issued_at.timestamp_nanos_opt().unwrap() + 1_000_000_000;
    ingest(&facts, &correction_at(later)).await.unwrap();

    let mut linker = Linker::default();
    let r = linker.pass(s.as_ref(), &facts).await.unwrap();
    assert_eq!(
        (r.recorded.len(), r.unlinked.len()),
        (1, 0),
        "{:?}",
        r.unlinked
    );
    let r = linker.pass(s.as_ref(), &facts).await.unwrap();
    assert_eq!((r.recorded.len(), r.unlinked.len()), (0, 0), "handled once");
    // A fresh linker (a restarted service) finds it already recorded.
    let r = Linker::default().pass(s.as_ref(), &facts).await.unwrap();
    assert_eq!((r.recorded.len(), r.unlinked.len()), (0, 0));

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
}

#[tokio::test]
async fn a_correction_links_nothing_it_cannot_place() {
    // Before anything was accepted from its thread.
    let s = Arc::new(MemStore::new());
    let accepted = verdict(s.as_ref(), "org", "sha256:a", "linux", "accept").await;
    attempt_on(s.as_ref(), &accepted, THREAD).await;
    let early = MemFactStore::new();
    ingest(&early, &correction_at(1)).await.unwrap();
    let r = Linker::default().pass(s.as_ref(), &early).await.unwrap();
    assert_eq!((r.recorded.len(), r.unlinked.len()), (0, 1));

    // Accepted work exists, but no attempt on the correction's thread made
    // it: a contract's own thread is not a trace thread.
    let s = Arc::new(MemStore::new());
    let accepted = verdict(s.as_ref(), "org", "sha256:a", "linux", "accept").await;
    attempt_on(s.as_ref(), &accepted, "main").await;
    let on_main = MemFactStore::new();
    let later = accepted.issued_at.timestamp_nanos_opt().unwrap() + 1_000_000_000;
    let mut spans = correction_at(later);
    for sp in &mut spans {
        sp.attributes
            .insert("verdict.thread.id".into(), "main".into());
    }
    ingest(&on_main, &spans).await.unwrap();
    let r = Linker::default().pass(s.as_ref(), &on_main).await.unwrap();
    assert_eq!(
        (r.recorded.len(), r.unlinked.len()),
        (0, 1),
        "a correction on thread `main` does not match an attempt on the contract's `main`"
    );
    let facts = MemFactStore::new();
    ingest(&facts, &correction_at(later)).await.unwrap();

    // The thread matches accepted work in two organizations: neither is guessed.
    let s = Arc::new(MemStore::new());
    let ours = verdict(s.as_ref(), "org", "sha256:a", "linux", "accept").await;
    let theirs = verdict(s.as_ref(), "other", "sha256:a", "linux", "accept").await;
    attempt_on(s.as_ref(), &ours, THREAD).await;
    attempt_on(s.as_ref(), &theirs, THREAD).await;
    let r = Linker::default().pass(s.as_ref(), &facts).await.unwrap();
    assert_eq!(
        (r.recorded.len(), r.unlinked.len()),
        (0, 1),
        "{:?}",
        r.unlinked
    );
    for (org, v) in [("org", ours.id), ("other", theirs.id)] {
        assert!(s.outcomes_for_verdict(org, v).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn an_outage_stops_a_pass_and_the_next_one_links() {
    let s = Arc::new(MemStore::new());
    let accepted = verdict(s.as_ref(), "org", "sha256:a", "linux", "accept").await;
    attempt_on(s.as_ref(), &accepted, THREAD).await;
    let facts = MemFactStore::new();
    let later = accepted.issued_at.timestamp_nanos_opt().unwrap() + 1_000_000_000;
    ingest(&facts, &correction_at(later)).await.unwrap();

    let mut linker = Linker::default();
    s.set_down(true);
    assert!(linker.pass(s.as_ref(), &facts).await.is_err());
    s.set_down(false);
    let r = linker.pass(s.as_ref(), &facts).await.unwrap();
    assert_eq!(
        r.recorded.len(),
        1,
        "the correction was not marked handled by the failed pass"
    );
}

#[tokio::test]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres_links_a_trace_correction_once() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let (s, facts) = oss_verdict_store::StoreUrl::parse(&url)
        .unwrap()
        .open_with_facts(true)
        .await
        .unwrap();
    let facts = facts.expect("Postgres keeps trace facts");
    // Its own organization, thread and trace ids, so runs share a database.
    let run = format!(
        "{}{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let org = format!("org-{run}");
    let thread = format!("thr-{run}");
    let accepted = verdict(s.as_ref(), &org, "sha256:a", "linux", "accept").await;
    attempt_on(s.as_ref(), &accepted, &thread).await;
    let later = accepted.issued_at.timestamp_nanos_opt().unwrap() + 1_000_000_000;
    let mut spans = correction_at(later);
    for sp in &mut spans {
        sp.trace_id = format!("{run}{}", sp.trace_id);
        sp.attributes
            .insert("verdict.thread.id".into(), thread.clone());
        for e in &mut sp.events {
            e.trace_id = sp.trace_id.clone();
        }
    }
    ingest(facts.as_ref(), &spans).await.unwrap();

    // Other runs' corrections may share the database, so judge by this
    // verdict's outcomes, not by pass totals.
    let mut linker = Linker::default();
    linker.pass(s.as_ref(), facts.as_ref()).await.unwrap();
    Linker::default()
        .pass(s.as_ref(), facts.as_ref())
        .await
        .unwrap();
    let o = s.outcomes_for_verdict(&org, accepted.id).await.unwrap();
    assert_eq!(
        o.len(),
        1,
        "recorded once, though a restarted service read it again"
    );
    assert_eq!(o[0].outcome.cites.as_deref(), Some("D-022"));
    // The rate counts it once its window has passed.
    let rate = s
        .observed_accepts(&org, chrono::Utc::now(), 50)
        .await
        .unwrap();
    assert_eq!(
        rate.accepts,
        [oss_verdict_store::ObservedAccept {
            first_verdict_id: accepted.id,
            boomerang_verdict_id: Some(accepted.id),
            first_at: accepted.issued_at,
            corrected_at: Some(o[0].recorded_at),
            clean_at: None,
        }]
    );
}

/// A fact store that records the `since` each pass asks for.
struct Watched {
    inner: MemFactStore,
    asked: std::sync::Mutex<Vec<Option<chrono::DateTime<chrono::Utc>>>>,
}

#[async_trait::async_trait]
impl oss_verdict_store::FactStore for Watched {
    async fn upsert_span(
        &self,
        f: &oss_verdict_store::canon::SpanFact,
    ) -> Result<oss_verdict_store::UpsertOutcome, oss_verdict_store::StoreError> {
        self.inner.upsert_span(f).await
    }
    async fn upsert_event(
        &self,
        f: &oss_verdict_store::canon::EventFact,
    ) -> Result<oss_verdict_store::UpsertOutcome, oss_verdict_store::StoreError> {
        self.inner.upsert_event(f).await
    }
    async fn span_count(&self) -> Result<i64, oss_verdict_store::StoreError> {
        self.inner.span_count().await
    }
    async fn model_call_count(&self) -> Result<i64, oss_verdict_store::StoreError> {
        self.inner.model_call_count().await
    }
    async fn span_conflicts(
        &self,
    ) -> Result<Vec<oss_verdict_store::SpanConflict>, oss_verdict_store::StoreError> {
        self.inner.span_conflicts().await
    }
    async fn event_conflicts(
        &self,
    ) -> Result<Vec<oss_verdict_store::EventConflict>, oss_verdict_store::StoreError> {
        self.inner.event_conflicts().await
    }
    async fn get_checkpoint(
        &self,
        source: &str,
    ) -> Result<oss_verdict_store::Checkpoint, oss_verdict_store::StoreError> {
        self.inner.get_checkpoint(source).await
    }
    async fn set_checkpoint(
        &self,
        source: &str,
        cp: &oss_verdict_store::Checkpoint,
    ) -> Result<(), oss_verdict_store::StoreError> {
        self.inner.set_checkpoint(source, cp).await
    }
    async fn thread_summary(
        &self,
        thread: &str,
    ) -> Result<oss_verdict_store::ThreadSummary, oss_verdict_store::StoreError> {
        self.inner.thread_summary(thread).await
    }
    async fn corrections_after_acceptance(
        &self,
        since: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<Vec<oss_verdict_store::TraceCorrection>, oss_verdict_store::StoreError> {
        self.asked.lock().unwrap().push(since);
        self.inner.corrections_after_acceptance(since).await
    }
}

#[tokio::test]
async fn each_pass_reads_from_where_the_last_left_off() {
    let s = Arc::new(MemStore::new());
    let accepted = verdict(s.as_ref(), "org", "sha256:a", "linux", "accept").await;
    attempt_on(s.as_ref(), &accepted, THREAD).await;
    let facts = Watched {
        inner: MemFactStore::new(),
        asked: Default::default(),
    };
    let later = accepted.issued_at.timestamp_nanos_opt().unwrap() + 1_000_000_000;
    ingest(&facts, &correction_at(later)).await.unwrap();
    let stored = facts
        .inner
        .corrections_after_acceptance(None)
        .await
        .unwrap()[0]
        .seen_at;

    let mut linker = Linker::default();
    linker.pass(s.as_ref(), &facts).await.unwrap();
    linker.pass(s.as_ref(), &facts).await.unwrap();
    // A pass that finds nothing new does not move the read position back.
    linker.pass(s.as_ref(), &facts).await.unwrap();
    let asked = facts.asked.lock().unwrap().clone();
    let reread = chrono::Duration::seconds(60);
    assert_eq!(
        asked,
        [None, Some(stored - reread), Some(stored - reread)],
        "the first pass reads everything, later ones from the newest stored, less a minute"
    );
}

#[tokio::test]
async fn a_correction_lands_on_the_newest_work_accepted_before_it() {
    let s = Arc::new(MemStore::new());
    let older = verdict(s.as_ref(), "org", "sha256:a", "linux", "accept").await;
    let newer = verdict(s.as_ref(), "org", "sha256:b", "linux", "accept").await;
    attempt_on(s.as_ref(), &older, THREAD).await;
    attempt_on(s.as_ref(), &newer, THREAD).await;
    let facts = MemFactStore::new();
    let later = newer.issued_at.timestamp_nanos_opt().unwrap() + 1_000_000_000;
    ingest(&facts, &correction_at(later)).await.unwrap();
    let r = Linker::default().pass(s.as_ref(), &facts).await.unwrap();
    assert_eq!(r.recorded.len(), 1, "{:?}", r.unlinked);
    assert_eq!(
        s.outcomes_for_verdict("org", newer.id).await.unwrap().len(),
        1
    );
    assert!(s
        .outcomes_for_verdict("org", older.id)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn an_unlinked_correction_is_reported_once() {
    let s = Arc::new(MemStore::new());
    let facts = MemFactStore::new();
    ingest(&facts, &correction_at(1)).await.unwrap();
    let mut linker = Linker::default();
    let r = linker.pass(s.as_ref(), &facts).await.unwrap();
    assert_eq!((r.recorded.len(), r.unlinked.len()), (0, 1));
    let r = linker.pass(s.as_ref(), &facts).await.unwrap();
    assert_eq!(
        (r.recorded.len(), r.unlinked.len()),
        (0, 0),
        "reported once"
    );
}

/// A launcher sets the thread on the agent's process, so it arrives as a
/// resource attribute, not on the span. Linking must use it, and the
/// agent's own session id must still be kept with the span.
#[tokio::test]
async fn a_thread_set_on_the_resource_links_corrections() {
    let s = Arc::new(MemStore::new());
    let accepted = verdict(s.as_ref(), "org", "sha256:a", "linux", "accept").await;
    attempt_on(s.as_ref(), &accepted, "launcher-thread").await;
    let later = accepted.issued_at.timestamp_nanos_opt().unwrap() + 1_000_000_000;
    let otlp = json!({ "resourceSpans": [{
        "resource": { "attributes": [
            {"key": "service.name", "value": {"stringValue": "some-agent"}},
            {"key": "verdict.thread.id", "value": {"stringValue": "launcher-thread"}}
        ]},
        "scopeSpans": [{ "spans": [{
            "traceId": "0af7651916cd43dd8448eb211c80319c",
            "spanId": "b7ad6b7169203331",
            "name": "agent.turn",
            "startTimeUnixNano": later.to_string(),
            "endTimeUnixNano": (later + 1).to_string(),
            "attributes": [
                {"key": "gen_ai.conversation.id", "value": {"stringValue": "session-42"}}
            ],
            "events": [{
                "name": "verdict.correction",
                "timeUnixNano": later.to_string(),
                "attributes": [
                    {"key": "post_acceptance", "value": {"boolValue": true}},
                    {"key": "verdict.idempotency_key", "value": {"stringValue": "corr-1"}}
                ]
            }]
        }]}]
    }]});
    let spans = parse_traces(&otlp).unwrap();
    let fact = oss_verdict_store::canon::SpanFact::from_raw(&spans[0]);
    assert_eq!(fact.thread_id.as_deref(), Some("launcher-thread"));
    assert_eq!(
        fact.payload["attributes"]["gen_ai.conversation.id"], "session-42",
        "the agent's session id is kept with the span"
    );
    let facts = MemFactStore::new();
    ingest(&facts, &spans).await.unwrap();
    let r = Linker::default().pass(s.as_ref(), &facts).await.unwrap();
    assert_eq!(r.recorded.len(), 1, "{:?}", r.unlinked);
    assert_eq!(
        s.outcomes_for_verdict("org", accepted.id)
            .await
            .unwrap()
            .len(),
        1
    );
}

/// `GET /v1/metrics/attempts` counts an organization's attempts by label,
/// and refuses a query it cannot answer; `POST /v1/attempts` takes what the
/// work was and took, and refuses an amount that is not a number of 0 or more.
#[tokio::test]
async fn attempts_are_counted_by_label() {
    let s: Arc<dyn Store> = Arc::new(MemStore::new());
    let v = verdict(&*s, "org", "sha256:a", "env", "accept").await;
    let app = oss_verdict_server::app(s.clone());
    let attempt = |id: &str, extra: Value| {
        let mut body = json!({
            "id": id, "thread_id": "t", "contract_id": v.verdict.contract_id,
            "tenant_id": "org", "project_id": "p",
            "principal_issuer": "i", "principal_subject": "s",
            "model_version": "m",
        });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        Request::post("/v1/attempts")
            .header("content-type", "application/json")
            .header("idempotency-key", id)
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let (code, got) = call(
        &app,
        attempt(
            "a1",
            json!({"kind": "fix", "cost_usd": 0.5, "duration_secs": 3}),
        ),
    )
    .await;
    assert_eq!(code, 202, "{got}");
    let (_, got) = get(&app, "/v1/attempts/org/a1").await;
    assert_eq!(
        (&got["kind"], &got["cost_usd"], &got["duration_secs"]),
        (&json!("fix"), &json!(0.5), &json!(3.0))
    );
    let (code, got) = call(&app, attempt("a2", json!({"cost_usd": -1}))).await;
    assert_eq!(code, 400, "{got}");

    let (code, got) = get(&app, "/v1/metrics/attempts?tenant=org&by=model").await;
    assert_eq!(code, 200, "{got}");
    assert_eq!(
        got,
        json!({"by": "model", "since_days": 30, "groups": [
            {"key": "m", "attempts": 1, "accepted": 0, "rejected": 0, "boomerangs": 0,
             "cost_usd": 0.5, "duration_secs": 3.0}]}),
        "an attempt recorded without a run has no verdict"
    );
    for bad in [
        "/v1/metrics/attempts?by=model",
        "/v1/metrics/attempts?tenant=org",
        "/v1/metrics/attempts?tenant=org&by=colour",
        "/v1/metrics/attempts?tenant=org&by=kind&since_days=0",
        "/v1/metrics/attempts?tenant=org&by=kind&since_days=3651",
    ] {
        let (code, got) = get(&app, bad).await;
        assert_eq!(code, 400, "{bad}: {got}");
    }
}
