//! One suite, every backend: memory, SQLite and Postgres keep the same records
//! under the same rules. Each case uses its own organization, so all cases can
//! share one database. Postgres needs DATABASE_URL.

use oss_verdict_store::pg::MIGRATOR;
use oss_verdict_store::sqlite::SQLITE_MIGRATOR;
use oss_verdict_store::{
    group_attempts, AttemptGroup, AttemptLabel, AttemptWork, ContractKey, DecisionFilter,
    EvidenceFilter, IdemClaim, MemStore, NewArtifact, NewAttempt, NewContract, NewEvidence,
    NewOutcome, NewRun, NewVerdict, ObservedAccept, OpenError, OutcomeLabel, OutcomeSource,
    PgStore, Redo, SqliteStore, Store, StoreError, StoreUrl, StoredVerdict, VerdictObligationRow,
};
use std::sync::Arc;

type S = Arc<dyn Store>;

fn key(org: &str, version: u32) -> ContractKey {
    ContractKey {
        tenant: org.into(),
        project: "p".into(),
        thread: "t".into(),
        version,
    }
}

fn contract(org: &str, version: u32) -> NewContract {
    NewContract {
        key: key(org, version),
        digest: format!("sha256:{org}{version}"),
        author_model: "m".into(),
        checks: serde_json::json!([{"id": "c", "run": "true", "timeout_secs": 600}]),
        decision_refs: vec!["ref-1".into()],
        content_hashes: serde_json::json!({"f": "ab"}),
    }
}

fn attempt(org: &str, id: &str, contract_id: i64) -> NewAttempt {
    NewAttempt {
        id: id.into(),
        thread_id: "t".into(),
        contract_id,
        tenant_id: org.into(),
        project_id: "p".into(),
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
        model_provider: Some("prov".into()),
        model_version: None,
        generation_settings: Some(serde_json::json!({"temperature": 0.5})),
        toolset_version: None,
        shim_policy_version: None,
        active_shims: vec!["a".into(), "b".into()],
        environment_id: Some("env".into()),
        input_artifact_digest: None,
        budget: None,
    }
}

fn artifact(org: &str, digest: &str, kind: &str) -> NewArtifact {
    NewArtifact {
        artifact_digest: digest.into(),
        kind: kind.into(),
        reference: None,
        thread_id: "t".into(),
        tenant_id: org.into(),
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
    }
}

fn evidence(org: &str, contract_id: i64, attempt: &str, digest: &str) -> NewEvidence {
    NewEvidence {
        contract_id,
        obligation_id: "o1".into(),
        attempt_id: attempt.into(),
        artifact_digest: digest.into(),
        environment_id: Some("env".into()),
        procedure_id: Some("c".into()),
        procedure_version: Some("1".into()),
        producer_identity: Some("runner".into()),
        tenant_id: org.into(),
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
        check_run_id: None,
        observation: serde_json::json!({"result": "pass", "confidence": 0.75}),
        limitations: vec!["l".into()],
        collection_status: "complete".into(),
        artifact_match: true,
    }
}

fn verdict(org: &str, contract_id: i64, env: &str, evidence_ids: Vec<i64>) -> NewVerdict {
    NewVerdict {
        contract_id,
        contract_version: 1,
        artifact_digest: "sha256:a".into(),
        environment_id: env.into(),
        evaluator_version: "e1".into(),
        decision: "accept".into(),
        accepted_scope: Some(serde_json::json!({"artifact_digest": "sha256:a"})),
        limitations: vec!["l".into()],
        next_action: None,
        runner_id: "r".into(),
        tenant_id: org.into(),
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
        obligations: vec![VerdictObligationRow {
            obligation_id: "o1".into(),
            state: "supported".into(),
            evidence_ids,
            reason: Some("why".into()),
        }],
    }
}

fn conflict<T: std::fmt::Debug>(r: Result<T, StoreError>, what: &str) {
    assert!(
        matches!(r, Err(StoreError::Conflict(_))),
        "{what}: expected a conflict, got {r:?}"
    );
}

async fn contracts(s: &S) {
    let obligations = serde_json::json!([{"id": "o1", "claim": "c"}]);
    let c = s
        .insert_contract_with_obligations(contract("c-org", 1), obligations.clone())
        .await
        .unwrap();
    assert_eq!(c.obligations, obligations);
    let got = s.get_contract(&key("c-org", 1)).await.unwrap().unwrap();
    assert_eq!(got, c, "a contract reads back exactly as stored");
    assert_eq!(
        s.get_contract_by_id("c-org", c.id).await.unwrap(),
        Some(c.clone())
    );
    assert_eq!(s.get_contract_by_id("c-other", c.id).await.unwrap(), None);
    assert_eq!(s.get_contract(&key("c-org", 2)).await.unwrap(), None);
    conflict(
        s.insert_contract(contract("c-org", 1)).await,
        "the same key twice",
    );
    let v2 = s.insert_contract(contract("c-org", 2)).await.unwrap();
    assert_eq!(v2.obligations, serde_json::json!([]));
}

async fn attempts(s: &S) {
    let a = s.insert_contract(contract("a-org", 1)).await.unwrap();
    let b = s.insert_contract(contract("a-other", 1)).await.unwrap();
    let stored = s
        .insert_attempt(attempt("a-org", "at", a.id))
        .await
        .unwrap();
    assert_eq!(
        s.get_attempt("a-org", "at").await.unwrap(),
        Some(stored),
        "an attempt reads back exactly as stored"
    );
    // Attempt ids are unique only within an organization.
    s.insert_attempt(attempt("a-other", "at", b.id))
        .await
        .unwrap();
    assert_eq!(
        s.get_attempt("a-other", "at")
            .await
            .unwrap()
            .unwrap()
            .attempt
            .contract_id,
        b.id
    );
    assert_eq!(s.get_attempt("a-nobody", "at").await.unwrap(), None);
    conflict(
        s.insert_attempt(attempt("a-org", "at", a.id)).await,
        "a repeated attempt",
    );
    conflict(
        s.insert_attempt(attempt("a-org", "at2", b.id)).await,
        "an attempt on another organization's contract",
    );
}

async fn evidence_rules(s: &S) {
    let c = s.insert_contract(contract("e-org", 1)).await.unwrap();
    let other = s.insert_contract(contract("e-org", 2)).await.unwrap();
    s.insert_attempt(attempt("e-org", "at", c.id))
        .await
        .unwrap();
    let e = s
        .attach_evidence(
            artifact("e-org", "sha256:a", "git_tree"),
            evidence("e-org", c.id, "at", "sha256:a"),
        )
        .await
        .unwrap();
    // The artifact is registered once; a second attach keeps it.
    let mut second = evidence("e-org", c.id, "at", "sha256:a");
    second.obligation_id = "o2".into();
    let e2 = s
        .attach_evidence(artifact("e-org", "sha256:a", "manifest"), second)
        .await
        .unwrap();
    conflict(
        s.insert_artifact(artifact("e-org", "sha256:a", "git_tree"))
            .await,
        "a registered artifact",
    );

    let filter = |obligation: Option<&str>, digest: Option<&str>| EvidenceFilter {
        tenant_id: "e-org".into(),
        contract_id: c.id,
        obligation_id: obligation.map(Into::into),
        artifact_digest: digest.map(Into::into),
    };
    assert_eq!(
        s.query_evidence(&filter(None, None)).await.unwrap(),
        vec![e.clone(), e2.clone()]
    );
    assert_eq!(
        s.query_evidence(&filter(Some("o1"), None)).await.unwrap(),
        vec![e.clone()]
    );
    assert_eq!(
        s.query_evidence(&filter(None, Some("sha256:b")))
            .await
            .unwrap(),
        vec![]
    );
    let mut foreign = filter(None, None);
    foreign.tenant_id = "e-other".into();
    assert_eq!(
        s.query_evidence(&foreign).await.unwrap(),
        vec![],
        "another organization's read"
    );

    for (what, edit) in [
        ("an unknown result", serde_json::json!({"result": "FAIL"})),
        ("no result", serde_json::json!({})),
        (
            "a text confidence",
            serde_json::json!({"result": "pass", "confidence": "0.9"}),
        ),
        (
            "a confidence above 1",
            serde_json::json!({"result": "pass", "confidence": 1.5}),
        ),
    ] {
        let mut bad = evidence("e-org", c.id, "at", "sha256:a");
        bad.observation = edit;
        conflict(s.insert_evidence(bad).await, what);
    }
    let mut bad = evidence("e-org", c.id, "at", "sha256:a");
    bad.collection_status = "Complete".into();
    conflict(s.insert_evidence(bad).await, "an unknown collection status");
    conflict(
        s.insert_evidence(evidence("e-org", other.id, "at", "sha256:a"))
            .await,
        "evidence citing an attempt of another contract",
    );
    conflict(
        s.insert_evidence(evidence("e-other", c.id, "at", "sha256:a"))
            .await,
        "evidence in another organization",
    );

    // A refused attach leaves no artifact behind.
    conflict(
        s.attach_evidence(
            artifact("e-org", "sha256:z", "git_tree"),
            evidence("e-org", c.id, "missing-attempt", "sha256:z"),
        )
        .await,
        "evidence for an unknown attempt",
    );
    s.insert_artifact(artifact("e-org", "sha256:z", "git_tree"))
        .await
        .expect("the refused attach left its artifact behind");
}

async fn verdicts(s: &S) {
    let c = s.insert_contract(contract("v-org", 1)).await.unwrap();
    let a = s
        .insert_verdict(verdict("v-org", c.id, "env-a", vec![1, 2]))
        .await
        .unwrap();
    let mut rejected = verdict("v-org", c.id, "env-b", vec![]);
    rejected.decision = "reject".into();
    rejected.accepted_scope = None;
    rejected.next_action = Some("repair_or_reject".into());
    let b = s.insert_verdict(rejected).await.unwrap();
    let read = |env: &'static str| {
        let s = s.clone();
        async move {
            s.get_verdict(&key("v-org", 1), "sha256:a", env, "e1")
                .await
                .unwrap()
        }
    };
    assert_eq!(
        read("env-a").await,
        Some(a.clone()),
        "a verdict reads back exactly as stored"
    );
    assert_eq!(read("env-b").await, Some(b));
    assert_eq!(read("env-c").await, None);
    assert_eq!(
        s.get_verdict(&key("v-org", 1), "sha256:a", "env-a", "e2")
            .await
            .unwrap(),
        None,
        "another evaluator version"
    );
    conflict(
        s.insert_verdict(verdict("v-org", c.id, "env-a", vec![]))
            .await,
        "one environment twice",
    );
    conflict(
        s.insert_verdict(verdict("v-org", c.id, "", vec![])).await,
        "no environment",
    );
    conflict(
        s.insert_verdict(verdict("v-other", c.id, "env-a", vec![]))
            .await,
        "a verdict on another organization's contract",
    );

    // Malformed verdicts are refused whole: nothing is left in their
    // environment, not even a header without its obligation rows.
    type Edit = fn(&mut NewVerdict);
    let bad: [(&str, Edit); 4] = [
        ("an unknown state", |v| {
            v.obligations[0].state = "fine".into()
        }),
        ("an unknown decision", |v| v.decision = "maybe".into()),
        ("an accept without a scope", |v| v.accepted_scope = None),
        ("a reject with a scope", |v| v.decision = "reject".into()),
    ];
    for (i, (what, edit)) in bad.into_iter().enumerate() {
        let env = format!("bad-{i}");
        let mut v = verdict("v-org", c.id, &env, vec![]);
        edit(&mut v);
        conflict(s.insert_verdict(v).await, what);
        assert_eq!(
            s.get_verdict(&key("v-org", 1), "sha256:a", &env, "e1")
                .await
                .unwrap(),
            None,
            "{what} left a record behind"
        );
    }
}

/// A run of `attempt` in `env`: evidence for `o1` (from check `c1`) and
/// `o2` (from `c2`) on the files `sha256:a`, and a verdict that weighed one
/// each.
fn run(org: &str, contract_id: i64, attempt_id: &str, env: &str) -> NewRun {
    let piece = |obligation: &str, check: &str| NewEvidence {
        obligation_id: obligation.into(),
        procedure_id: Some(check.into()),
        environment_id: Some(env.into()),
        ..evidence(org, contract_id, attempt_id, "sha256:a")
    };
    let mut v = verdict(org, contract_id, env, vec![]);
    v.obligations.push(VerdictObligationRow {
        obligation_id: "o2".into(),
        state: "supported".into(),
        evidence_ids: vec![],
        reason: None,
    });
    NewRun {
        attempt: NewAttempt {
            environment_id: Some(env.into()),
            ..attempt(org, attempt_id, contract_id)
        },
        artifact: artifact(org, "sha256:a", "manifest"),
        evidence: vec![piece("o1", "c1"), piece("o2", "c2")],
        verdict: v,
        weighed: vec![vec![0], vec![1]],
        redo: None,
        work: AttemptWork::default(),
    }
}

async fn runs(s: &S) {
    let c = s.insert_contract(contract("r-org", 1)).await.unwrap();
    let all = || async {
        s.query_evidence(&EvidenceFilter {
            tenant_id: "r-org".into(),
            contract_id: c.id,
            obligation_id: None,
            artifact_digest: None,
        })
        .await
        .unwrap()
    };
    let verdict_in = |env: &str| {
        let (s, env) = (s.clone(), env.to_owned());
        async move {
            s.get_verdict(&key("r-org", 1), "sha256:a", &env, "e1")
                .await
                .unwrap()
        }
    };

    // A run is stored whole, and reads back record by record.
    let first = s.record_run(run("r-org", c.id, "at", "env")).await.unwrap();
    assert_eq!(
        s.get_attempt("r-org", "at").await.unwrap(),
        Some(first.attempt.clone())
    );
    assert_eq!(all().await, first.evidence, "in the order given");
    assert_eq!(verdict_in("env").await, Some(first.verdict.clone()));
    // Each row cites the evidence just stored for it, by its new id.
    let (e1, e2) = (first.evidence[0].id, first.evidence[1].id);
    assert_ne!(e1, e2);
    let cited: Vec<&[i64]> = first
        .verdict
        .verdict
        .obligations
        .iter()
        .map(|o| o.evidence_ids.as_slice())
        .collect();
    assert_eq!(cited, [&[e1][..], &[e2][..]]);
    conflict(
        s.insert_artifact(artifact("r-org", "sha256:a", "git_tree"))
            .await,
        "the artifact a run registered",
    );

    // A verdict that already exists: the second run stores nothing.
    conflict(
        s.record_run(run("r-org", c.id, "at-late", "env")).await,
        "a run whose verdict exists",
    );
    assert_eq!(s.get_attempt("r-org", "at-late").await.unwrap(), None);
    assert_eq!(all().await, first.evidence);
    assert_eq!(verdict_in("env").await, Some(first.verdict.clone()));

    // Whatever else is refused, the run is refused whole: a taken attempt
    // id, evidence the store cannot take (after a piece it could), and a
    // verdict it cannot take (after everything else).
    conflict(
        s.record_run(run("r-org", c.id, "at", "env-taken")).await,
        "a run with a taken attempt id",
    );
    let mut bad = run("r-org", c.id, "at-bad", "env-bad");
    bad.artifact.artifact_digest = "sha256:new".into();
    for e in &mut bad.evidence {
        e.artifact_digest = "sha256:new".into();
    }
    bad.evidence[1].observation = serde_json::json!({"result": "FAIL"});
    conflict(s.record_run(bad).await, "a run with malformed evidence");
    let mut bad = run("r-org", c.id, "at-bad", "env-bad");
    bad.verdict.decision = "maybe".into();
    conflict(s.record_run(bad).await, "a run with a malformed verdict");
    let mut bad = run("r-org", c.id, "at-bad", "env-bad");
    bad.weighed = vec![vec![0], vec![2]];
    assert!(
        matches!(s.record_run(bad).await, Err(StoreError::Internal(_))),
        "a run citing evidence it does not carry"
    );
    assert_eq!(s.get_attempt("r-org", "at-bad").await.unwrap(), None);
    assert_eq!(all().await, first.evidence);
    for env in ["env-taken", "env-bad"] {
        assert_eq!(verdict_in(env).await, None, "{env}");
    }
    s.insert_artifact(artifact("r-org", "sha256:new", "manifest"))
        .await
        .expect("the refused run left its artifact behind");

    // Two runs at once for one verdict: one is stored, whole, and the other
    // is a conflict that stores nothing.
    let (a, b) = tokio::join!(
        s.record_run(run("r-org", c.id, "at-a", "env-race")),
        s.record_run(run("r-org", c.id, "at-b", "env-race"))
    );
    let (won, lost, loser) = match (a, b) {
        (Ok(won), lost @ Err(_)) => (won, lost, "at-b"),
        (lost @ Err(_), Ok(won)) => (won, lost, "at-a"),
        (a, b) => panic!("one of two racing runs is stored: {a:?} {b:?}"),
    };
    conflict(lost, "the run that lost the race");
    assert_eq!(s.get_attempt("r-org", loser).await.unwrap(), None);
    assert_eq!(verdict_in("env-race").await, Some(won.verdict.clone()));
    let stored = [first.evidence.clone(), won.evidence.clone()].concat();
    assert_eq!(all().await, stored);

    // The latest piece each check produced, whatever the files or the
    // environment; evidence that names no check is left out.
    s.insert_attempt(attempt("r-org", "at-api", c.id))
        .await
        .unwrap();
    let mut unnamed = evidence("r-org", c.id, "at-api", "sha256:a");
    unnamed.procedure_id = None;
    s.insert_evidence(unnamed).await.unwrap();
    let mut newer = evidence("r-org", c.id, "at-api", "sha256:new");
    newer.procedure_id = Some("c1".into());
    let newer = s.insert_evidence(newer).await.unwrap();
    assert_eq!(
        s.latest_evidence_per_procedure("r-org", c.id, None)
            .await
            .unwrap(),
        vec![won.evidence[1].clone(), newer.clone()],
        "ordered by id"
    );
    assert_eq!(
        s.latest_evidence_per_procedure("r-other", c.id, None)
            .await
            .unwrap(),
        vec![]
    );
    // With an environment, the latest each check produced there: later
    // evidence from another environment does not hide it.
    assert_eq!(
        s.latest_evidence_per_procedure("r-org", c.id, Some("env-race"))
            .await
            .unwrap(),
        won.evidence,
        "the run in env-race"
    );
    assert_eq!(
        s.latest_evidence_per_procedure("r-org", c.id, Some("env"))
            .await
            .unwrap(),
        vec![first.evidence[1].clone(), newer],
        "the run in env, and the piece attached there later"
    );
    for (org, env) in [("r-org", "env-nowhere"), ("r-other", "env")] {
        assert_eq!(
            s.latest_evidence_per_procedure(org, c.id, Some(env))
                .await
                .unwrap(),
            vec![],
            "{org} {env}"
        );
    }
}

/// A run that redoes the verdict `revises`, for `reason`.
fn redo(org: &str, contract_id: i64, attempt_id: &str, env: &str, revises: i64) -> NewRun {
    NewRun {
        redo: Some(Redo {
            revises,
            reason: format!("why {attempt_id}"),
        }),
        ..run(org, contract_id, attempt_id, env)
    }
}

/// `run`, rejecting.
fn rejecting(mut run: NewRun) -> NewRun {
    run.verdict.decision = "reject".into();
    run.verdict.accepted_scope = None;
    run
}

async fn redos(s: &S) {
    let org = "redo-org";
    let c = s.insert_contract(contract(org, 1)).await.unwrap();
    let newest = |env: &str| {
        let (s, env) = (s.clone(), env.to_owned());
        async move {
            s.get_verdict(&key(org, 1), "sha256:a", &env, "e1")
                .await
                .unwrap()
        }
    };
    let revision = |v: &StoredVerdict| (v.revision, v.revises, v.redo_reason.clone());

    // Nothing to redo: the files have no verdict yet.
    conflict(
        s.record_run(redo(org, c.id, "at-none", "env", 1)).await,
        "a redo of files without a verdict",
    );
    // The first verdict is revision 1 and revises nothing, by either route.
    let first = s.record_run(run(org, c.id, "at-1", "env")).await.unwrap();
    assert_eq!(revision(&first.verdict), (1, None, None));
    let elsewhere = s
        .insert_verdict(verdict(org, c.id, "env-2", vec![]))
        .await
        .unwrap();
    assert_eq!(revision(&elsewhere), (1, None, None));
    // A redo names the newest verdict for its own files and environment.
    conflict(
        s.record_run(redo(org, c.id, "at-wrong", "env", elsewhere.id))
            .await,
        "a redo naming another environment's verdict",
    );

    // A redo is stored whole as the next revision, and is the verdict that
    // counts from then on, whatever it says. The first stays as it was.
    let second = s
        .record_run(rejecting(redo(org, c.id, "at-2", "env", first.verdict.id)))
        .await
        .unwrap();
    assert_eq!(
        revision(&second.verdict),
        (2, Some(first.verdict.id), Some("why at-2".into()))
    );
    assert_eq!(second.verdict.verdict.decision, "reject");
    assert_eq!(newest("env").await, Some(second.verdict.clone()));
    assert_eq!(
        s.get_verdict_by_id(org, first.verdict.id).await.unwrap(),
        Some(first.verdict.clone())
    );
    assert_eq!(
        s.get_verdict_by_id(org, second.verdict.id).await.unwrap(),
        Some(second.verdict.clone())
    );
    let cited = |v: &StoredVerdict| -> Vec<i64> {
        v.verdict
            .obligations
            .iter()
            .flat_map(|o| o.evidence_ids.clone())
            .collect()
    };
    let ids = |r: &oss_verdict_store::StoredRun| -> Vec<i64> {
        r.evidence.iter().map(|e| e.id).collect()
    };
    assert_eq!(cited(&second.verdict), ids(&second));
    assert_eq!(cited(&first.verdict), ids(&first));
    assert_eq!(newest("env-2").await, Some(elsewhere.clone()));

    // Without a redo, judged files stay a conflict, by either route; and a
    // redo of a verdict that was already redone is one too.
    conflict(
        s.record_run(run(org, c.id, "at-plain", "env")).await,
        "a plain run of files that were redone",
    );
    conflict(
        s.insert_verdict(verdict(org, c.id, "env", vec![])).await,
        "a plain verdict for files that were redone",
    );
    conflict(
        s.record_run(redo(org, c.id, "at-stale", "env", first.verdict.id))
            .await,
        "a redo of a verdict that is not the newest",
    );
    for refused in ["at-none", "at-wrong", "at-plain", "at-stale"] {
        assert_eq!(
            s.get_attempt(org, refused).await.unwrap(),
            None,
            "{refused}"
        );
    }
    assert_eq!(newest("env").await, Some(second.verdict.clone()));

    // Two redos of one verdict at once: one is stored, whole, and the other
    // is a conflict that stores nothing.
    let (a, b) = tokio::join!(
        s.record_run(redo(org, c.id, "at-a", "env", second.verdict.id)),
        s.record_run(redo(org, c.id, "at-b", "env", second.verdict.id))
    );
    let (won, lost, loser) = match (a, b) {
        (Ok(won), lost @ Err(_)) => (won, lost, "at-b"),
        (lost @ Err(_), Ok(won)) => (won, lost, "at-a"),
        (a, b) => panic!("one of two racing redos is stored: {a:?} {b:?}"),
    };
    conflict(lost, "the redo that lost the race");
    assert_eq!(s.get_attempt(org, loser).await.unwrap(), None);
    assert_eq!(won.verdict.revision, 3);
    assert_eq!(won.verdict.revises, Some(second.verdict.id));
    assert_eq!(newest("env").await, Some(won.verdict.clone()));
    let all = s
        .query_evidence(&EvidenceFilter {
            tenant_id: org.into(),
            contract_id: c.id,
            obligation_id: None,
            artifact_digest: None,
        })
        .await
        .unwrap();
    assert_eq!(all.len(), 6, "three runs' evidence, and no refused run's");

    // A verdict from a service that predates revisions reads as revision 1.
    let mut old = serde_json::to_value(&first.verdict).unwrap();
    for field in ["revision", "revises", "redo_reason"] {
        assert!(
            old.as_object_mut().unwrap().remove(field).is_some(),
            "{field}"
        );
    }
    assert_eq!(
        serde_json::from_value::<StoredVerdict>(old).unwrap(),
        first.verdict
    );

    // What happened to accepted work reads only the verdicts that count.
    let org = "redo-out";
    let c = s.insert_contract(contract(org, 1)).await.unwrap();
    let on_thread = |mut r: NewRun| {
        r.attempt.thread_id = "conv-redo".into();
        r
    };
    let soon = chrono::Utc::now() + chrono::Duration::hours(1);
    let observed = || async {
        let o = s.observed_accepts(org, soon, 50).await.unwrap();
        assert_eq!((o.pending, o.came_back), (0, 0));
        o.accepts
    };
    let linked = || async {
        s.accepts_from_trace_thread("conv-redo", soon, 50)
            .await
            .unwrap()
            .into_iter()
            .map(|t| t.verdict_id)
            .collect::<Vec<_>>()
    };
    let accepted = s
        .record_run(on_thread(run(org, c.id, "o-1", "env")))
        .await
        .unwrap()
        .verdict;
    let returned = s
        .insert_outcome(NewOutcome {
            tenant_id: org.into(),
            verdict_id: accepted.id,
            label: OutcomeLabel::Boomerang,
            source: OutcomeSource::Manual,
            cites: None,
            note: None,
            trace_event_id: None,
            principal_issuer: "i".into(),
            principal_subject: "s".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        observed().await,
        [ObservedAccept {
            first_verdict_id: accepted.id,
            boomerang_verdict_id: Some(accepted.id),
            first_at: accepted.issued_at,
            corrected_at: Some(returned.recorded_at),
            clean_at: None,
        }]
    );
    assert_eq!(linked().await, [accepted.id]);
    // Redone into a reject, the files are not accepted work any more.
    let rejected = s
        .record_run(rejecting(redo(org, c.id, "o-2", "env", accepted.id)))
        .await
        .unwrap()
        .verdict;
    assert_eq!(observed().await, [], "the accept was redone into a reject");
    assert_eq!(
        linked().await,
        [0_i64; 0],
        "the accept was redone into a reject"
    );
    // Redone into an accept, they are again, from that verdict on. The
    // outcome of the verdict that was replaced stays on it.
    let again = s
        .record_run(redo(org, c.id, "o-3", "env", rejected.id))
        .await
        .unwrap()
        .verdict;
    assert_eq!(
        observed().await,
        [ObservedAccept {
            first_verdict_id: again.id,
            first_at: again.issued_at,
            corrected_at: None,
            clean_at: None,
            boomerang_verdict_id: None
        }]
    );
    assert_eq!(linked().await, [again.id]);
    assert_eq!(
        s.outcomes_for_verdict(org, accepted.id)
            .await
            .unwrap()
            .len(),
        1
    );
}

async fn decisions(s: &S) {
    let freeze = |org: &'static str, version: u32, obligations: serde_json::Value| {
        let s = s.clone();
        async move {
            s.insert_contract_with_obligations(contract(org, version), obligations)
                .await
                .unwrap()
        }
    };
    // Every verdict gets its own distinct rows (ids, states, evidence), so a
    // loader that mixed rows between verdicts could not read back as stored.
    let issue = |org: &'static str, contract_id: i64, env: &'static str| {
        let s = s.clone();
        async move {
            let mut v = verdict(org, contract_id, env, vec![]);
            v.obligations = vec![
                VerdictObligationRow {
                    obligation_id: format!("{env}-{contract_id}-a"),
                    state: "supported".into(),
                    evidence_ids: vec![contract_id],
                    reason: None,
                },
                VerdictObligationRow {
                    obligation_id: format!("{env}-{contract_id}-b"),
                    state: "unknown".into(),
                    evidence_ids: vec![contract_id + 100, 7],
                    reason: Some(format!("{env} {contract_id}")),
                },
            ];
            s.insert_verdict(v).await.unwrap()
        }
    };
    let find = |org: &'static str, d: &'static str, before: Option<i64>, limit: u32| {
        let s = s.clone();
        async move {
            s.verdicts_for_decision(&DecisionFilter {
                tenant_id: org.into(),
                decision_ref: d.into(),
                before,
                limit,
            })
            .await
            .unwrap()
        }
    };

    let c1 = freeze(
        "d-org",
        1,
        serde_json::json!([{"id": "o1", "decision_ref": "D-1"}, {"id": "o2"}]),
    )
    .await;
    let c2 = freeze(
        "d-org",
        2,
        serde_json::json!([{"id": "o1", "decision_ref": "D-2"}, {"id": "o3", "decision_ref": "D-1"}]),
    )
    .await;
    // Only an obligation's own decision_ref counts, matched exactly: not a
    // longer ref, and not the contract-level decision_refs.
    let mut near = contract("d-org", 3);
    near.decision_refs = vec!["D-1".into()];
    let c3 = s
        .insert_contract_with_obligations(
            near,
            serde_json::json!([{"id": "o1", "decision_ref": "D-10"}]),
        )
        .await
        .unwrap();
    // When two obligations cite the decision, the verdict is listed once.
    let c4 = freeze(
        "d-org",
        4,
        serde_json::json!([{"id": "o1", "decision_ref": "D-3"}, {"id": "o2", "decision_ref": "D-3"}]),
    )
    .await;
    // A decision_ref or id that is not a string never matches.
    let c5 = freeze(
        "d-org",
        5,
        serde_json::json!([
            {"id": 7, "decision_ref": "D-4"},
            {"id": "o2", "decision_ref": ["D-4"]},
            {"id": "o3", "decision_ref": {"a": 1}},
            {"id": "o4", "decision_ref": 1},
            {"id": "o5", "decision_ref": null}
        ]),
    )
    .await;
    let foreign = freeze(
        "d-other",
        1,
        serde_json::json!([{"id": "o1", "decision_ref": "D-1"}]),
    )
    .await;

    let v1 = issue("d-org", c1.id, "env-a").await;
    let v2 = issue("d-org", c2.id, "env-a").await;
    let v3 = issue("d-org", c3.id, "env-a").await;
    let v4 = issue("d-org", c1.id, "env-b").await;
    let v5 = issue("d-org", c4.id, "env-a").await;
    let _v6 = issue("d-org", c5.id, "env-a").await;
    let vf = issue("d-other", foreign.id, "env-a").await;

    assert_eq!(
        find("d-org", "D-1", None, 10).await,
        vec![v4.clone(), v2.clone(), v1.clone()],
        "newest first, exactly as stored (each with its own distinct rows), this organization only"
    );
    assert_eq!(
        find("d-org", "D-1", None, 2).await,
        vec![v4.clone(), v2.clone()],
        "limit"
    );
    assert_eq!(
        find("d-org", "D-1", Some(v4.id), 10).await,
        vec![v2.clone(), v1.clone()],
        "before"
    );
    assert_eq!(
        find("d-org", "D-1", Some(v2.id), 10).await,
        vec![v1],
        "the last page"
    );
    assert_eq!(find("d-org", "D-2", None, 10).await, vec![v2]);
    assert_eq!(find("d-org", "D-10", None, 10).await, vec![v3]);
    assert_eq!(
        find("d-org", "D-3", None, 10).await,
        vec![v5],
        "two obligations cite it, listed once"
    );
    assert_eq!(
        find("d-org", "d-1", None, 10).await,
        vec![],
        "case-sensitive"
    );
    assert_eq!(
        find("d-org", "D-9", None, 10).await,
        vec![],
        "unknown decision"
    );
    for not_a_string in ["D-4", "[\"D-4\"]", "{\"a\":1}", "1", "null"] {
        assert_eq!(
            find("d-org", not_a_string, None, 10).await,
            vec![],
            "a decision_ref or id that is not a string: {not_a_string}"
        );
    }
    assert_eq!(find("d-other", "D-1", None, 10).await, vec![vf]);

    // What "cites" means, on the contracts as read back.
    let read = |id: i64| {
        let s = s.clone();
        async move { s.get_contract_by_id("d-org", id).await.unwrap().unwrap() }
    };
    assert_eq!(read(c1.id).await.obligations_citing("D-1"), ["o1"]);
    assert_eq!(read(c2.id).await.obligations_citing("D-1"), ["o3"]);
    assert_eq!(read(c4.id).await.obligations_citing("D-3"), ["o1", "o2"]);
    assert!(read(c3.id).await.obligations_citing("D-1").is_empty());
    assert!(read(c5.id).await.obligations_citing("D-4").is_empty());
}

async fn outcomes(s: &S) {
    let org = "out-org";
    let c = s.insert_contract(contract(org, 1)).await.unwrap();
    let accepted = s
        .insert_verdict(verdict(org, c.id, "a", vec![]))
        .await
        .unwrap();
    // The same files accepted in a second environment: the same work.
    let accepted_elsewhere = s
        .insert_verdict(verdict(org, c.id, "a2", vec![]))
        .await
        .unwrap();
    let mut rejected = verdict(org, c.id, "b", vec![]);
    rejected.decision = "reject".into();
    rejected.accepted_scope = None;
    let rejected = s.insert_verdict(rejected).await.unwrap();
    assert_eq!(
        s.get_verdict_by_id(org, accepted.id).await.unwrap(),
        Some(accepted.clone())
    );
    assert_eq!(
        s.get_verdict_by_id("elsewhere", accepted.id).await.unwrap(),
        None
    );

    let outcome = |verdict_id, label, source, event: Option<&str>| NewOutcome {
        tenant_id: org.into(),
        verdict_id,
        label,
        source,
        cites: Some("D-1".into()),
        note: None,
        trace_event_id: event.map(Into::into),
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
    };
    let manual = s
        .insert_outcome(outcome(
            accepted.id,
            OutcomeLabel::Clean,
            OutcomeSource::Manual,
            None,
        ))
        .await
        .unwrap();
    // The boomerang lands on the other environment's verdict of the same work.
    let returned = s
        .insert_outcome(outcome(
            accepted_elsewhere.id,
            OutcomeLabel::Boomerang,
            OutcomeSource::Trace,
            Some("ev1"),
        ))
        .await
        .unwrap();
    conflict(
        s.insert_outcome(outcome(
            accepted.id,
            OutcomeLabel::Boomerang,
            OutcomeSource::Trace,
            Some("ev1"),
        ))
        .await,
        "the same trace event twice",
    );
    conflict(
        s.insert_outcome(outcome(
            accepted.id,
            OutcomeLabel::Clean,
            OutcomeSource::Trace,
            None,
        ))
        .await,
        "a trace outcome without its event",
    );
    conflict(
        s.insert_outcome(outcome(
            accepted.id,
            OutcomeLabel::Clean,
            OutcomeSource::Manual,
            Some("ev-manual"),
        ))
        .await,
        "a manual outcome naming a trace event",
    );
    conflict(
        s.insert_outcome(outcome(
            rejected.id,
            OutcomeLabel::Clean,
            OutcomeSource::Manual,
            None,
        ))
        .await,
        "a verdict that did not accept",
    );
    let mut foreign = outcome(
        accepted.id,
        OutcomeLabel::Clean,
        OutcomeSource::Manual,
        None,
    );
    foreign.tenant_id = "elsewhere".into();
    conflict(
        s.insert_outcome(foreign).await,
        "a verdict in another organization",
    );
    // Another organization's accepted verdict cannot take an event already recorded.
    let other = "out-other";
    let oc = s.insert_contract(contract(other, 1)).await.unwrap();
    let theirs = s
        .insert_verdict(verdict(other, oc.id, "a", vec![]))
        .await
        .unwrap();
    let mut again = outcome(
        theirs.id,
        OutcomeLabel::Boomerang,
        OutcomeSource::Trace,
        Some("ev1"),
    );
    again.tenant_id = other.into();
    conflict(
        s.insert_outcome(again).await,
        "one trace event in two organizations",
    );
    assert_eq!(
        s.outcomes_for_verdict(org, accepted.id).await.unwrap(),
        vec![manual.clone()],
        "exactly as stored"
    );

    // Work counts once its first accept is older than the window, whatever
    // was recorded before then.
    let mut later = verdict(org, c.id, "c", vec![]);
    later.artifact_digest = "sha256:later".into();
    let later = s.insert_verdict(later).await.unwrap();
    let clean = s
        .insert_outcome(outcome(
            later.id,
            OutcomeLabel::Clean,
            OutcomeSource::Manual,
            None,
        ))
        .await
        .unwrap();
    let week_ago = chrono::Utc::now() - chrono::Duration::days(7);
    let o = s.observed_accepts(org, week_ago, 1).await.unwrap();
    assert_eq!(o.latest.len(), 1);
    assert_eq!(o.latest[0].first_verdict_id, later.id);
    assert_eq!(o.latest[0].clean_at, Some(clean.recorded_at));
    let zero = s.observed_accepts(org, week_ago, 0).await.unwrap();
    assert!(zero.latest.is_empty() && zero.accepts.is_empty());
    assert_eq!((zero.pending, zero.came_back), (2, 1));
    assert_eq!(
        (o.accepts, o.pending, o.came_back),
        (vec![], 2, 1),
        "nothing observed yet, one piece already came back, and the limit caps \
         only what is observed"
    );
    let o = s.observed_accepts(org, later.issued_at, 50).await.unwrap();
    assert_eq!(
        o.accepts.first().map(|a| a.first_verdict_id),
        Some(later.id),
        "work accepted exactly at the window's edge is observed"
    );
    assert_eq!(o.pending, 0, "and not also pending");
    let soon = chrono::Utc::now() + chrono::Duration::hours(1);
    let o = s.observed_accepts(org, soon, 50).await.unwrap();
    assert_eq!(
        o.accepts,
        [
            ObservedAccept {
                first_verdict_id: later.id,
                first_at: later.issued_at,
                corrected_at: None,
                clean_at: Some(clean.recorded_at),
                boomerang_verdict_id: None
            },
            ObservedAccept {
                first_verdict_id: accepted.id,
                first_at: accepted.issued_at,
                corrected_at: Some(returned.recorded_at),
                clean_at: Some(manual.recorded_at),
                boomerang_verdict_id: Some(accepted_elsewhere.id)
            },
        ],
        "newest first, each environment's accept of the same files counted once, \
         and the reject never"
    );
    assert_eq!((o.pending, o.came_back), (0, 0));
    assert_eq!(
        s.observed_accepts(org, soon, 1).await.unwrap().accepts,
        [ObservedAccept {
            first_verdict_id: later.id,
            first_at: later.issued_at,
            corrected_at: None,
            clean_at: Some(clean.recorded_at),
            boomerang_verdict_id: None
        }],
        "the newest, and a clean label is not a boomerang"
    );

    // The trace link: accepted verdicts whose files an attempt on the trace
    // thread gave evidence for.
    let mut a = attempt(org, "out-at", c.id);
    a.thread_id = "conv-1".into();
    s.insert_attempt(a).await.unwrap();
    s.attach_evidence(
        artifact(org, "sha256:a", "git_tree"),
        evidence(org, c.id, "out-at", "sha256:a"),
    )
    .await
    .unwrap();
    let from = |thread: &str, at| {
        let s = s.clone();
        let thread = thread.to_owned();
        async move {
            s.accepts_from_trace_thread(&thread, at, 50)
                .await
                .unwrap()
                .into_iter()
                .map(|t| (t.tenant_id, t.verdict_id))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        from("conv-1", soon).await,
        [(org.to_owned(), accepted_elsewhere.id)],
        "the organization's newest accept; not the reject, nor files the thread did not touch"
    );
    assert_eq!(from("conv-1", week_ago).await, [], "nothing accepted yet");
    assert_eq!(from("other-thread", soon).await, []);
    // An attempt on its contract's own thread was not on a trace thread.
    s.insert_attempt(attempt(org, "out-own", c.id))
        .await
        .unwrap();
    s.attach_evidence(
        artifact(org, "sha256:a", "git_tree"),
        evidence(org, c.id, "out-own", "sha256:a"),
    )
    .await
    .unwrap();
    assert_eq!(from("t", soon).await, [], "the contract's own thread");
    // The same thread id in another organization is reported too.
    let mut b = attempt(other, "out-at", oc.id);
    b.thread_id = "conv-1".into();
    s.insert_attempt(b).await.unwrap();
    s.attach_evidence(
        artifact(other, "sha256:a", "git_tree"),
        evidence(other, oc.id, "out-at", "sha256:a"),
    )
    .await
    .unwrap();
    let found = from("conv-1", soon).await;
    let orgs: std::collections::BTreeSet<&str> = found.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!((found.len(), orgs.len()), (2, 2), "one per organization");

    // A piece of work is one set of files under one contract, observed from
    // its first accept; a reject never counts.
    let w = "out-work";
    let c1 = s.insert_contract(contract(w, 1)).await.unwrap();
    let mut q = contract(w, 1);
    q.key.project = "q".into();
    q.digest = "sha256:q".into();
    let c2 = s.insert_contract(q).await.unwrap();
    let first = s
        .insert_verdict(verdict(w, c1.id, "linux", vec![]))
        .await
        .unwrap();
    let again = s
        .insert_verdict(verdict(w, c1.id, "mac", vec![]))
        .await
        .unwrap();
    let other_contract = s
        .insert_verdict(verdict(w, c2.id, "linux", vec![]))
        .await
        .unwrap();
    let mut no = verdict(w, c1.id, "linux", vec![]);
    no.artifact_digest = "sha256:rejected".into();
    no.decision = "reject".into();
    no.accepted_scope = None;
    s.insert_verdict(no).await.unwrap();
    let mixed = s.observed_accepts(w, first.issued_at, 1).await.unwrap();
    assert_eq!(
        mixed
            .latest
            .iter()
            .map(|a| a.first_verdict_id)
            .collect::<Vec<_>>(),
        [other_contract.id]
    );
    assert_eq!(
        mixed
            .accepts
            .iter()
            .map(|a| a.first_verdict_id)
            .collect::<Vec<_>>(),
        [first.id]
    );
    let o = s.observed_accepts(w, first.issued_at, 50).await.unwrap();
    assert_eq!(
        o.latest
            .iter()
            .map(|a| a.first_verdict_id)
            .collect::<Vec<_>>(),
        [other_contract.id, first.id]
    );
    assert_eq!(
        (
            o.accepts
                .iter()
                .map(|a| a.first_verdict_id)
                .collect::<Vec<_>>(),
            o.pending
        ),
        (vec![first.id], 1),
        "observed from its first accept though accepted again since; the other \
         contract's work still pending; the reject nowhere"
    );
    let o = s.observed_accepts(w, soon, 50).await.unwrap();
    assert_eq!(o.latest, o.accepts);
    assert_eq!(
        o.accepts
            .iter()
            .map(|a| a.first_verdict_id)
            .collect::<Vec<_>>(),
        [other_contract.id, first.id]
    );
    // The trace link follows the attempt's contract, not only its files.
    let mut wa = attempt(w, "w-at", c1.id);
    wa.thread_id = "conv-w".into();
    s.insert_attempt(wa).await.unwrap();
    s.attach_evidence(
        artifact(w, "sha256:a", "git_tree"),
        evidence(w, c1.id, "w-at", "sha256:a"),
    )
    .await
    .unwrap();
    assert_eq!(
        from("conv-w", soon).await,
        [(w.to_owned(), again.id)],
        "the newest accept of that contract's files, not the newer one under another contract"
    );
}

async fn idempotency(s: &S) {
    assert_eq!(
        s.idem_claim("scope", "k", "h1").await.unwrap(),
        IdemClaim::New
    );
    assert_eq!(
        s.idem_claim("scope", "k", "h1").await.unwrap(),
        IdemClaim::InProgress
    );
    assert_eq!(
        s.idem_claim("scope", "k", "h2").await.unwrap(),
        IdemClaim::Mismatch
    );
    s.idem_complete("scope", "k", 202).await.unwrap();
    assert_eq!(
        s.idem_claim("scope", "k", "h1").await.unwrap(),
        IdemClaim::Replay { status: 202 }
    );
    // A late release (e.g. from a request whose lease was reclaimed) must not
    // erase a completed claim.
    s.idem_release("scope", "k").await.unwrap();
    assert_eq!(
        s.idem_claim("scope", "k", "h1").await.unwrap(),
        IdemClaim::Replay { status: 202 }
    );
    assert_eq!(
        s.idem_claim("other-scope", "k", "h1").await.unwrap(),
        IdemClaim::New
    );
    s.idem_release("other-scope", "k").await.unwrap();
    assert_eq!(
        s.idem_claim("other-scope", "k", "h9").await.unwrap(),
        IdemClaim::New
    );
}

/// What an attempt's work was and took is stored on it, a run's attempt is
/// counted with the verdict the run issued, and the counts group by label.
async fn attempt_work(s: &S) {
    let org = "w-org";
    let c = s.insert_contract(contract(org, 1)).await.unwrap();
    let fix = |cost: Option<f64>, secs: Option<f64>| AttemptWork {
        kind: Some("fix".into()),
        cost_usd: cost,
        duration_secs: secs,
    };
    let lone = s
        .insert_attempt_with(attempt(org, "w-lone", c.id), fix(Some(0.5), None))
        .await
        .unwrap();
    assert_eq!(lone.work, fix(Some(0.5), None));
    assert_eq!(
        s.get_attempt(org, "w-lone").await.unwrap(),
        Some(lone),
        "the work reads back exactly as stored"
    );
    let plain = s
        .insert_attempt(attempt(org, "w-plain", c.id))
        .await
        .unwrap();
    assert_eq!(plain.work, AttemptWork::default());
    for (id, bad) in [
        ("w-neg", fix(Some(-0.01), None)),
        ("w-nan", fix(Some(f64::NAN), None)),
        ("w-inf", fix(None, Some(f64::INFINITY))),
    ] {
        assert!(
            s.insert_attempt_with(attempt(org, id, c.id), bad)
                .await
                .is_err(),
            "{id} is refused"
        );
        assert_eq!(s.get_attempt(org, id).await.unwrap(), None, "{id}");
    }

    // A rejected run by model a, then an accepted run by model b that came
    // back: each run's attempt keeps its work and counts with its verdict.
    let model = |m: &str, mut r: NewRun, w: AttemptWork| {
        r.attempt.model_version = Some(m.into());
        r.work = w;
        r
    };
    let rejected = s
        .record_run(model(
            "a",
            rejecting(run(org, c.id, "w-a", "env-a")),
            fix(Some(0.01), None),
        ))
        .await
        .unwrap();
    assert_eq!(rejected.attempt.work, fix(Some(0.01), None));
    assert_eq!(
        s.get_attempt(org, "w-a").await.unwrap().unwrap().work,
        fix(Some(0.01), None),
        "a rejected run's attempt keeps its work"
    );
    let accepted = s
        .record_run(model(
            "b",
            run(org, c.id, "w-b", "env-b"),
            fix(Some(0.2), Some(12.0)),
        ))
        .await
        .unwrap();
    s.insert_outcome(NewOutcome {
        tenant_id: org.into(),
        verdict_id: accepted.verdict.id,
        label: OutcomeLabel::Boomerang,
        source: OutcomeSource::Manual,
        cites: None,
        note: None,
        trace_event_id: None,
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
    })
    .await
    .unwrap();
    // A clean outcome is not a boomerang.
    let clean = s
        .record_run(model(
            "b",
            run(org, c.id, "w-c", "env-c"),
            AttemptWork::default(),
        ))
        .await
        .unwrap();
    s.insert_outcome(NewOutcome {
        tenant_id: org.into(),
        verdict_id: clean.verdict.id,
        label: OutcomeLabel::Clean,
        source: OutcomeSource::Manual,
        cites: None,
        note: None,
        trace_event_id: None,
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
    })
    .await
    .unwrap();

    let since = chrono::Utc::now() - chrono::Duration::days(1);
    let tallies = s.attempt_tallies(org, since).await.unwrap();
    assert_eq!(tallies.len(), 5, "every attempt of the organization");
    let group = |key: &str, n: [i64; 4], cost: f64, secs: f64| AttemptGroup {
        key: key.into(),
        attempts: n[0],
        accepted: n[1],
        rejected: n[2],
        boomerangs: n[3],
        cost_usd: cost,
        duration_secs: secs,
    };
    assert_eq!(
        group_attempts(&tallies, AttemptLabel::Model),
        [
            group("a", [1, 0, 1, 0], 0.01, 0.0),
            group("b", [2, 2, 0, 1], 0.2, 12.0),
            group("(none)", [2, 0, 0, 0], 0.5, 0.0),
        ]
    );
    assert_eq!(
        group_attempts(&tallies, AttemptLabel::Kind),
        [
            group("fix", [3, 1, 1, 1], 0.71, 12.0),
            group("(none)", [2, 1, 0, 0], 0.0, 0.0),
        ]
    );
    assert_eq!(
        group_attempts(&tallies, AttemptLabel::Harness),
        [group("(none)", [5, 2, 1, 1], 0.71, 12.0)]
    );
    let later = chrono::Utc::now() + chrono::Duration::days(1);
    assert!(
        s.attempt_tallies(org, later).await.unwrap().is_empty(),
        "attempts started before `since` are left out"
    );
    assert!(
        s.attempt_tallies("w-nobody", since)
            .await
            .unwrap()
            .is_empty(),
        "another organization's attempts are left out"
    );
}

async fn repairs(s: &S) {
    let org = "repairs";
    let c = s.insert_contract(contract(org, 1)).await.unwrap();
    let original = s
        .record_run(run(org, c.id, "repairs-1", "env"))
        .await
        .unwrap()
        .verdict;
    let target = |contract_id, digest: &str| {
        let mut v = verdict(org, contract_id, "env", vec![]);
        v.artifact_digest = digest.into();
        v.accepted_scope = Some(serde_json::json!({"artifact_digest":digest}));
        v
    };
    let fixed = s
        .insert_verdict(target(c.id, "sha256:fixed"))
        .await
        .unwrap();
    let declaration = || NewOutcome {
        tenant_id: org.into(),
        verdict_id: original.id,
        label: OutcomeLabel::Boomerang,
        source: OutcomeSource::Manual,
        cites: None,
        note: None,
        trace_event_id: None,
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
    };
    let mut other = contract(org, 1);
    other.key.project = "other".into();
    other.digest = "sha256:other".into();
    let other = s.insert_contract(other).await.unwrap();
    let wrong = s
        .insert_verdict(target(other.id, "sha256:wrong"))
        .await
        .unwrap();
    conflict(
        s.declare_repair(declaration(), wrong.id).await,
        "other project in same organization",
    );
    conflict(s.declare_repair(declaration(), original.id).await, "self");
    let same = s
        .insert_verdict(verdict(org, c.id, "other", vec![]))
        .await
        .unwrap();
    conflict(s.declare_repair(declaration(), same.id).await, "same files");
    let (one, two) = tokio::join!(
        s.declare_repair(declaration(), fixed.id),
        s.declare_repair(declaration(), fixed.id)
    );
    let recorded = one.unwrap();
    assert_eq!(recorded, two.unwrap());
    assert_eq!(
        s.outcomes_for_verdict(org, original.id)
            .await
            .unwrap()
            .len(),
        1
    );
    let mut changed = declaration();
    changed.note = Some("another claim".into());
    conflict(
        s.declare_repair(changed, fixed.id).await,
        "changed pair details",
    );
    assert_eq!(s.correction_history("empty-org").await.unwrap().reports, 0);
    let another = s
        .insert_verdict(target(c.id, "sha256:another"))
        .await
        .unwrap();
    s.declare_repair(declaration(), another.id).await.unwrap();
    let history = s.correction_history(org).await.unwrap();
    assert_eq!(
        (
            history.reports,
            history.corrected_acceptances,
            history.manual,
            history.trace
        ),
        (2, 1, 2, 0)
    );
    let rejected = s
        .record_run(rejecting(redo(org, c.id, "repairs-2", "env", original.id)))
        .await
        .unwrap()
        .verdict;
    assert_eq!(s.correction_history(org).await.unwrap(), history);
    s.record_run(redo(org, c.id, "repairs-3", "env", rejected.id))
        .await
        .unwrap();
    assert_eq!(s.correction_history(org).await.unwrap(), history);
    assert!(s
        .observed_accepts(org, chrono::Utc::now(), 50)
        .await
        .unwrap()
        .accepts
        .iter()
        .all(|a| a.corrected_at.is_none()));
    let newest = s.insert_verdict(target(c.id, "sha256:last")).await.unwrap();
    // An older declaration is a fact. Replaying it with a different
    // request key confirms that fact without recording a second outcome.
    assert_eq!(
        s.declare_repair(declaration(), fixed.id).await.unwrap(),
        recorded
    );
    let mut changed = declaration();
    changed.note = Some("not the original request".into());
    conflict(
        s.declare_repair(changed, fixed.id).await,
        "different metadata after redo",
    );
    conflict(
        s.declare_repair(declaration(), newest.id).await,
        "superseded original",
    );

    // Race a first declaration with a redo of the repairing verdict. If
    // the link wins, it survives only as history. No link can start after
    // the replacement and no repair can be charged twice.
    let earlier = s
        .insert_verdict(target(c.id, "sha256:earlier"))
        .await
        .unwrap();
    let repair = s
        .record_run(run(org, c.id, "repairs-4", "race"))
        .await
        .unwrap()
        .verdict;
    let offer = || NewOutcome {
        verdict_id: earlier.id,
        ..declaration()
    };
    let (linked, rechecked) = tokio::join!(
        s.declare_repair(offer(), repair.id),
        s.record_run(redo(org, c.id, "repairs-5", "race", repair.id))
    );
    rechecked.unwrap();
    let expected = match linked {
        Ok(row) => {
            assert_eq!(s.declare_repair(offer(), repair.id).await.unwrap(), row);
            1
        }
        Err(StoreError::Conflict(_)) => {
            conflict(
                s.declare_repair(offer(), repair.id).await,
                "new link after redo",
            );
            0
        }
        Err(e) => panic!("{e}"),
    };
    conflict(
        s.declare_repair(
            NewOutcome {
                verdict_id: newest.id,
                ..declaration()
            },
            repair.id,
        )
        .await,
        "new pair cannot point to a superseded repair",
    );
    assert_eq!(
        s.outcomes_for_verdict(org, earlier.id).await.unwrap().len(),
        expected
    );
    assert_eq!(
        s.correction_history(org).await.unwrap().reports,
        2 + expected as i64
    );
}

async fn suite(s: S) {
    s.ping().await.unwrap();
    contracts(&s).await;
    attempts(&s).await;
    evidence_rules(&s).await;
    verdicts(&s).await;
    runs(&s).await;
    redos(&s).await;
    decisions(&s).await;
    outcomes(&s).await;
    repairs(&s).await;
    attempt_work(&s).await;
    idempotency(&s).await;
}

#[tokio::test]
async fn memory() {
    suite(Arc::new(MemStore::new())).await;
}

async fn sqlite_file() -> (tempfile::TempDir, SqliteStore) {
    let dir = tempfile::tempdir().unwrap();
    let s = SqliteStore::open(&dir.path().join("verdicts.db"))
        .await
        .unwrap();
    s.migrate().await.unwrap();
    (dir, s)
}

#[tokio::test]
async fn sqlite() {
    let (_dir, s) = sqlite_file().await;
    suite(Arc::new(s)).await;
}

/// Two processes recording runs to one file (here, two stores opened on it)
/// take turns: of two runs for one verdict, one is stored and the other is a
/// conflict, never a busy or locked database.
#[tokio::test]
async fn sqlite_writers_on_one_file_take_turns() {
    let (dir, a) = sqlite_file().await;
    let b = SqliteStore::open(&dir.path().join("verdicts.db"))
        .await
        .unwrap();
    let c = a.insert_contract(contract("w-org", 1)).await.unwrap();
    for round in 0..20 {
        let env = format!("env-{round}");
        let (ra, rb) = tokio::join!(
            a.record_run(run("w-org", c.id, &format!("a-{round}"), &env)),
            b.record_run(run("w-org", c.id, &format!("b-{round}"), &env))
        );
        match (ra, rb) {
            (Ok(_), Err(StoreError::Conflict(_))) | (Err(StoreError::Conflict(_)), Ok(_)) => {}
            (ra, rb) => panic!("round {round}: {ra:?} {rb:?}"),
        }
    }
    let stored = a
        .query_evidence(&EvidenceFilter {
            tenant_id: "w-org".into(),
            contract_id: c.id,
            obligation_id: None,
            artifact_digest: None,
        })
        .await
        .unwrap();
    assert_eq!(stored.len(), 40, "two pieces for each of the 20 verdicts");
}

/// Both databases number their schema the same, so a version names one
/// schema whichever backend holds it.
#[tokio::test]
async fn sqlite_and_postgres_share_schema_versions() {
    let last = |m: &sqlx::migrate::Migrator| m.iter().map(|m| m.version).max();
    assert_eq!(last(&SQLITE_MIGRATOR), last(&MIGRATOR));
    let (_dir, s) = sqlite_file().await;
    assert_eq!(s.migration_version().await.unwrap(), last(&MIGRATOR));
}

/// A store set up by a newer oss-verdict is refused, not written to.
#[tokio::test]
async fn a_newer_schema_is_refused() {
    let (dir, s) = sqlite_file().await;
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (9999, 'from the future', 1, x'00', 0)",
    )
    .execute(s.pool())
    .await
    .unwrap();
    s.close().await.unwrap();
    let path = dir.path().join("verdicts.db");
    let url = StoreUrl::parse(&format!("sqlite://{}", path.display())).unwrap();
    match url.open(true).await {
        Err(OpenError::Refused { reason, .. }) => {
            assert!(reason.contains("newer oss-verdict"), "{reason}")
        }
        other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
    }
}

/// Once closed, the file alone holds every record, even while another
/// connection is reading it (which keeps the connections closing from
/// folding the write-ahead log in themselves).
#[tokio::test]
async fn a_closed_file_is_complete_on_its_own() {
    use sqlx::{Connection, Row};
    let (dir, s) = sqlite_file().await;
    let path = dir.path().join("verdicts.db");
    sqlx::query("CREATE TABLE kept (n INTEGER); INSERT INTO kept VALUES (7)")
        .execute(s.pool())
        .await
        .unwrap();
    let mut reader = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
    )
    .await
    .unwrap();
    sqlx::query("BEGIN").execute(&mut reader).await.unwrap();
    sqlx::query("SELECT n FROM kept")
        .fetch_one(&mut reader)
        .await
        .unwrap();
    let started = std::time::Instant::now();
    s.close().await.unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "closing waited for a reader of the latest records"
    );
    let copy = dir.path().join("copy.db");
    std::fs::copy(&path, &copy).unwrap();
    sqlx::query("ROLLBACK").execute(&mut reader).await.unwrap();
    reader.close().await.unwrap();
    let mut alone = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&copy),
    )
    .await
    .unwrap();
    let n: i64 = sqlx::query("SELECT n FROM kept")
        .fetch_one(&mut alone)
        .await
        .expect("the file alone lacks the last write")
        .get("n");
    assert_eq!(n, 7);
}

/// A new file held by another process (an exclusive transaction while the
/// file is set up) is waited for, not reported as unusable.
#[tokio::test]
async fn opening_waits_for_a_busy_file() {
    use sqlx::{Connection, Executor};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("verdicts.db");
    let mut holder = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    holder.execute("BEGIN EXCLUSIVE").await.unwrap();
    let release = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        holder.execute("COMMIT").await.unwrap();
        holder.close().await.unwrap();
    });
    let url = StoreUrl::parse(&format!("sqlite://{}", path.display())).unwrap();
    let opened = url.open(true).await.map(|_| ()).map_err(|e| e.to_string());
    release.await.unwrap();
    assert_eq!(opened, Ok(()), "a busy file was not waited for");
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn postgres(pool: sqlx::PgPool) {
    suite(Arc::new(PgStore::from_pool(pool))).await;
}

/// A SQLite store from before verdicts had revisions (schema 11) upgrades in
/// place: its verdicts keep their ids, rows and outcomes, read as revision 1
/// and can be redone.
#[tokio::test]
async fn a_sqlite_store_from_before_revisions_upgrades() {
    // Apply migrations up to 11 only, from a copy of their files.
    let dir = tempfile::tempdir().unwrap();
    let older = dir.path().join("migrations");
    std::fs::create_dir(&older).unwrap();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations-sqlite");
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if name.as_str() < "0012" {
            std::fs::copy(&path, older.join(&name)).unwrap();
        }
    }
    let s = SqliteStore::open(&dir.path().join("verdicts.db"))
        .await
        .unwrap();
    sqlx::migrate::Migrator::new(older.as_path())
        .await
        .unwrap()
        .run(s.pool())
        .await
        .unwrap();
    assert_eq!(s.migration_version().await.unwrap(), Some(11));
    let c = s.insert_contract(contract("up-org", 1)).await.unwrap();
    // Two verdicts as that schema stored them, the second with a gap in its
    // id, each with a row, and an outcome on the accepted one.
    for (id, env, decision, scope) in [
        (1_i64, "env", "accept", Some("{}")),
        (7_i64, "env-2", "reject", None),
    ] {
        sqlx::query(
            "INSERT INTO verdicts
                 (id, contract_id, contract_version, artifact_digest, environment_id,
                  evaluator_version, decision, accepted_scope, limitations, next_action,
                  runner_id, tenant_id, principal_issuer, principal_subject, issued_at)
             VALUES (?, ?, 1, 'sha256:a', ?, 'e1', ?, ?, '[\"l\"]', NULL, 'r', 'up-org', 'i', 's',
                     '2026-01-02T03:04:05.000006Z')",
        )
        .bind(id)
        .bind(c.id)
        .bind(env)
        .bind(decision)
        .bind(scope)
        .execute(s.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO verdict_obligations
                 (verdict_id, tenant_id, obligation_id, state, evidence_ids, reason)
             VALUES (?, 'up-org', 'o1', 'supported', '[]', 'why')",
        )
        .bind(id)
        .execute(s.pool())
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO outcomes
             (tenant_id, verdict_id, label, source, principal_issuer, principal_subject,
              recorded_at)
         VALUES ('up-org', 1, 'boomerang', 'manual', 'i', 's', '2026-01-02T03:04:06.000000Z')",
    )
    .execute(s.pool())
    .await
    .unwrap();

    s.migrate().await.unwrap();
    assert_eq!(
        s.migration_version().await.unwrap(),
        SQLITE_MIGRATOR.iter().map(|m| m.version).max()
    );
    let broken = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(s.pool())
        .await
        .unwrap();
    assert!(broken.is_empty(), "rows lost what they refer to");
    let leftover: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sqlite_master WHERE name = 'verdicts_before_0012'",
    )
    .fetch_one(s.pool())
    .await
    .unwrap();
    assert_eq!(leftover, 0);
    for (id, env, decision) in [(1, "env", "accept"), (7, "env-2", "reject")] {
        let v = s.get_verdict_by_id("up-org", id).await.unwrap().unwrap();
        assert_eq!(
            (v.revision, v.revises, v.redo_reason.clone()),
            (1, None, None),
            "verdict {id}"
        );
        assert_eq!(v.verdict.decision, decision);
        assert_eq!(v.verdict.environment_id, env);
        assert_eq!(v.verdict.limitations, ["l"]);
        assert_eq!(v.verdict.obligations.len(), 1, "verdict {id} kept its row");
        assert_eq!(
            v.issued_at
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            "2026-01-02T03:04:05.000006Z"
        );
        let newest = s
            .get_verdict(&key("up-org", 1), "sha256:a", env, "e1")
            .await
            .unwrap();
        assert_eq!(newest, Some(v));
    }
    assert_eq!(
        s.outcomes_for_verdict("up-org", 1).await.unwrap().len(),
        1,
        "the outcome kept its verdict"
    );
    // The old verdict can be redone, a plain run of its files cannot be
    // recorded, and new ids go on from the highest.
    conflict(
        s.record_run(run("up-org", c.id, "up-plain", "env")).await,
        "a plain run of files judged before the upgrade",
    );
    let redone = s
        .record_run(redo("up-org", c.id, "up-redo", "env", 1))
        .await
        .unwrap()
        .verdict;
    assert_eq!(
        (redone.id, redone.revision, redone.revises),
        (8, 2, Some(1))
    );
    // Verdicts and their rows are still insert-only.
    for statement in [
        "UPDATE verdicts SET runner_id = 'x'",
        "DELETE FROM verdicts",
        "UPDATE verdict_obligations SET reason = 'x'",
        "DELETE FROM verdict_obligations",
    ] {
        let err = sqlx::query(statement)
            .execute(s.pool())
            .await
            .expect_err(statement)
            .to_string();
        assert!(err.contains("insert-only"), "{statement}: {err}");
    }
}

/// A SQLite store from before attempts recorded their work upgrades: its
/// attempts read back with none, and are counted with none.
#[tokio::test]
async fn a_sqlite_store_from_before_attempt_work_upgrades() {
    let dir = tempfile::tempdir().unwrap();
    let older = dir.path().join("migrations");
    std::fs::create_dir(&older).unwrap();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations-sqlite");
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if name.as_str() < "0013" {
            std::fs::copy(&path, older.join(&name)).unwrap();
        }
    }
    let s = SqliteStore::open(&dir.path().join("work.db"))
        .await
        .unwrap();
    sqlx::migrate::Migrator::new(older.as_path())
        .await
        .unwrap()
        .run(s.pool())
        .await
        .unwrap();
    assert_eq!(s.migration_version().await.unwrap(), Some(12));
    let c = s.insert_contract(contract("wu-org", 1)).await.unwrap();
    sqlx::query(
        "INSERT INTO attempts
             (id, thread_id, contract_id, tenant_id, project_id, principal_issuer,
              principal_subject, model_version, started_at)
         VALUES ('old', 't', ?, 'wu-org', 'p', 'i', 's', 'm', ?)",
    )
    .bind(c.id)
    .bind(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true))
    .execute(s.pool())
    .await
    .unwrap();

    s.migrate().await.unwrap();
    let old = s.get_attempt("wu-org", "old").await.unwrap().unwrap();
    assert_eq!(old.attempt.model_version.as_deref(), Some("m"));
    assert_eq!(old.work, AttemptWork::default());
    let since = chrono::Utc::now() - chrono::Duration::days(1);
    let tallies = s.attempt_tallies("wu-org", since).await.unwrap();
    assert_eq!(
        group_attempts(&tallies, AttemptLabel::Kind),
        [AttemptGroup {
            key: "(none)".into(),
            attempts: 1,
            accepted: 0,
            rejected: 0,
            boomerangs: 0,
            cost_usd: 0.0,
            duration_secs: 0.0,
        }]
    );
}

/// In SQLite, as in Postgres, records are insert-only below the store too.
#[tokio::test]
async fn sqlite_records_are_insert_only() {
    let (_dir, s) = sqlite_file().await;
    let c = s.insert_contract(contract("i-org", 1)).await.unwrap();
    s.insert_attempt(attempt("i-org", "at", c.id))
        .await
        .unwrap();
    s.attach_evidence(
        artifact("i-org", "sha256:a", "git_tree"),
        evidence("i-org", c.id, "at", "sha256:a"),
    )
    .await
    .unwrap();
    let v = s
        .insert_verdict(verdict("i-org", c.id, "env", vec![]))
        .await
        .unwrap();
    s.insert_outcome(NewOutcome {
        tenant_id: "i-org".into(),
        verdict_id: v.id,
        label: OutcomeLabel::Clean,
        source: OutcomeSource::Manual,
        cites: None,
        note: None,
        trace_event_id: None,
        principal_issuer: "i".into(),
        principal_subject: "s".into(),
    })
    .await
    .unwrap();
    for (table, column) in [
        ("eval_contracts", "digest"),
        ("attempts", "thread_id"),
        ("artifacts", "kind"),
        ("evidence", "obligation_id"),
        ("verdicts", "runner_id"),
        ("verdict_obligations", "obligation_id"),
        ("outcomes", "label"),
    ] {
        for statement in [
            format!("UPDATE {table} SET {column} = {column}"),
            format!("DELETE FROM {table}"),
        ] {
            let err = sqlx::query(&statement)
                .execute(s.pool())
                .await
                .expect_err(&statement)
                .to_string();
            assert!(err.contains("insert-only"), "{statement}: {err}");
        }
    }
    // Idempotency keys are the one mutable table.
    s.idem_claim("scope", "k", "h").await.unwrap();
    s.idem_release("scope", "k").await.unwrap();
}
