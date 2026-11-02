//! Mirrors frozen contract intent c10 (plan §4.3): the M3 tables are
//! insert-only, evidence has no decision column (role separation), and the
//! store methods round-trip. Needs Postgres via DATABASE_URL.
use oss_verdict_store::pg::MIGRATOR;
use oss_verdict_store::{
    ContractKey, EvidenceFilter, NewArtifact, NewAttempt, NewContract, NewEvidence, NewVerdict,
    PgStore, Store, VerdictObligationRow,
};

fn contract() -> NewContract {
    NewContract {
        key: ContractKey {
            tenant: "org_1".into(),
            project: "p".into(),
            thread: "x".into(),
            version: 1,
        },
        digest: "sha256:aa".into(),
        author_model: "claude-opus-5.5".into(),
        checks: serde_json::json!([]),
        decision_refs: vec![],
        content_hashes: serde_json::json!({}),
    }
}

fn attempt(contract_id: i64) -> NewAttempt {
    NewAttempt {
        id: "attempt_1".into(),
        thread_id: "x".into(),
        contract_id,
        tenant_id: "org_1".into(),
        project_id: "p".into(),
        principal_issuer: "iss".into(),
        principal_subject: "sub".into(),
        model_provider: Some("anthropic".into()),
        model_version: Some("claude-opus-5.5".into()),
        generation_settings: None,
        toolset_version: None,
        shim_policy_version: None,
        active_shims: vec!["shim_a".into()],
        environment_id: Some("env_4".into()),
        input_artifact_digest: None,
        budget: None,
    }
}

fn artifact() -> NewArtifact {
    NewArtifact {
        artifact_digest: "sha256:deadbeef".into(),
        kind: "git_tree".into(),
        reference: Some("refs/heads/main".into()),
        thread_id: "x".into(),
        tenant_id: "org_1".into(),
        principal_issuer: "iss".into(),
        principal_subject: "sub".into(),
    }
}

fn evidence(contract_id: i64) -> NewEvidence {
    NewEvidence {
        contract_id,
        obligation_id: "o1".into(),
        attempt_id: "attempt_1".into(),
        artifact_digest: "sha256:deadbeef".into(),
        environment_id: Some("env_4".into()),
        procedure_id: Some("proc_2".into()),
        procedure_version: Some("3".into()),
        producer_identity: Some("runner".into()),
        tenant_id: "org_1".into(),
        principal_issuer: "iss".into(),
        principal_subject: "sub".into(),
        check_run_id: None,
        observation: serde_json::json!({"result": "pass"}),
        limitations: vec!["limited_to_recorded_workload".into()],
        collection_status: "complete".into(),
        artifact_match: true,
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn new_tables_round_trip_and_are_insert_only(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool.clone());

    // Round-trip: freeze a contract carrying obligations, then register the
    // attempt, artifact, evidence and verdict against it.
    let obligations = serde_json::json!([{ "id": "o1", "claim": "c" }]);
    let c = s
        .insert_contract_with_obligations(contract(), obligations.clone())
        .await
        .unwrap();
    assert_eq!(c.obligations, obligations);
    assert_eq!(
        s.get_contract(&contract().key)
            .await
            .unwrap()
            .unwrap()
            .obligations,
        obligations
    );

    let a = s.insert_attempt(attempt(c.id)).await.unwrap();
    assert_eq!(a.attempt.id, "attempt_1");
    assert_eq!(
        s.get_attempt("org_1", "attempt_1")
            .await
            .unwrap()
            .unwrap()
            .attempt
            .tenant_id,
        "org_1"
    );
    s.insert_artifact(artifact()).await.unwrap();
    let e = s.insert_evidence(evidence(c.id)).await.unwrap();

    let found = s
        .query_evidence(&EvidenceFilter {
            tenant_id: "org_1".into(),
            contract_id: c.id,
            obligation_id: Some("o1".into()),
            artifact_digest: Some("sha256:deadbeef".into()),
        })
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, e.id);

    let v = s
        .insert_verdict(NewVerdict {
            contract_id: c.id,
            contract_version: 1,
            artifact_digest: "sha256:deadbeef".into(),
            evaluator_version: "oss-verdict-evaluator-1".into(),
            decision: "accept".into(),
            accepted_scope: Some(serde_json::json!({"artifact": "sha256:deadbeef"})),
            limitations: vec![],
            next_action: None,
            runner_id: "runner".into(),
            tenant_id: "org_1".into(),
            principal_issuer: "iss".into(),
            principal_subject: "sub".into(),
            obligations: vec![VerdictObligationRow {
                obligation_id: "o1".into(),
                state: "supported".into(),
                evidence_ids: vec![e.id],
                reason: Some("fresh pass".into()),
            }],
        })
        .await
        .unwrap();
    let got = s
        .get_verdict(
            &contract().key,
            "sha256:deadbeef",
            "oss-verdict-evaluator-1",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.id, v.id);
    assert_eq!(got.verdict.decision, "accept");
    assert_eq!(got.verdict.obligations.len(), 1);
    assert_eq!(got.verdict.obligations[0].state, "supported");

    // Identity is unique: a second verdict for the same
    // (contract_version, artifact_digest, evaluator_version) conflicts.
    assert!(s
        .insert_verdict(NewVerdict {
            contract_id: c.id,
            contract_version: 1,
            artifact_digest: "sha256:deadbeef".into(),
            evaluator_version: "oss-verdict-evaluator-1".into(),
            decision: "accept".into(),
            accepted_scope: None,
            limitations: vec![],
            next_action: None,
            runner_id: "runner".into(),
            tenant_id: "org_1".into(),
            principal_issuer: "iss".into(),
            principal_subject: "sub".into(),
            obligations: vec![],
        })
        .await
        .is_err());

    // Insert-only: UPDATE and DELETE are rejected by the trigger on every new
    // table (column named per table so the statement parses and the trigger,
    // not a missing column, is what rejects it).
    for (t, col) in [
        ("oss_verdict.verdict_obligations", "obligation_id"),
        ("oss_verdict.verdicts", "runner_id"),
        ("oss_verdict.evidence", "obligation_id"),
        ("oss_verdict.attempts", "thread_id"),
        ("oss_verdict.artifacts", "kind"),
    ] {
        assert!(
            sqlx::query(&format!("UPDATE {t} SET {col} = {col}"))
                .execute(&pool)
                .await
                .is_err(),
            "{t} UPDATE must be rejected"
        );
        assert!(
            sqlx::query(&format!("DELETE FROM {t}"))
                .execute(&pool)
                .await
                .is_err(),
            "{t} DELETE must be rejected"
        );
    }

    // Role separation: evidence carries no acceptance decision column.
    let has_decision: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns
         WHERE table_schema='oss_verdict' AND table_name='evidence' AND column_name='decision')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!has_decision, "evidence must not have a decision column");
}
