//! The attempt, artifact, evidence and verdict tables are insert-only, and keep
//! the producer and evaluator roles separate at the schema level. Needs Postgres:
//! DATABASE_URL=postgres://... cargo test -p oss-verdict-contract -- --ignored
use oss_verdict_store::pg::MIGRATOR;
use oss_verdict_store::{
    ContractKey, NewArtifact, NewAttempt, NewContract, NewEvidence, NewVerdict, PgStore, Store,
    VerdictObligationRow,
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
        model_provider: None,
        model_version: None,
        generation_settings: None,
        toolset_version: None,
        shim_policy_version: None,
        active_shims: vec![],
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
        limitations: vec![],
        collection_status: "complete".into(),
        artifact_match: true,
    }
}

fn verdict(contract_id: i64) -> NewVerdict {
    NewVerdict {
        contract_id,
        contract_version: 1,
        artifact_digest: "sha256:deadbeef".into(),
        environment_id: "env_4".into(),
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
            evidence_ids: vec![],
            reason: Some("fresh pass".into()),
        }],
    }
}

/// A `SET col = col` UPDATE and a `DELETE` on a table that holds a row must both
/// be rejected by the insert-only trigger (the column is named so the statement
/// parses and it is the trigger, not a missing column, that rejects it).
async fn update_and_delete_rejected(pool: &sqlx::PgPool, table: &str, col: &str) {
    assert!(
        sqlx::query(&format!("UPDATE {table} SET {col} = {col}"))
            .execute(pool)
            .await
            .is_err(),
        "{table} UPDATE must be rejected"
    );
    assert!(
        sqlx::query(&format!("DELETE FROM {table}"))
            .execute(pool)
            .await
            .is_err(),
        "{table} DELETE must be rejected"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn verdicts_insert_only(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool.clone());
    let c = s.insert_contract(contract()).await.unwrap();
    s.insert_verdict(verdict(c.id)).await.unwrap();

    // Both the header and the per-obligation rows are append-only.
    update_and_delete_rejected(&pool, "oss_verdict.verdicts", "runner_id").await;
    update_and_delete_rejected(&pool, "oss_verdict.verdict_obligations", "obligation_id").await;
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn evidence_and_attempts_insert_only(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool.clone());
    let c = s.insert_contract(contract()).await.unwrap();
    s.insert_attempt(attempt(c.id)).await.unwrap();
    s.insert_artifact(artifact()).await.unwrap();
    s.insert_evidence(evidence(c.id)).await.unwrap();

    update_and_delete_rejected(&pool, "oss_verdict.evidence", "obligation_id").await;
    update_and_delete_rejected(&pool, "oss_verdict.attempts", "thread_id").await;
    update_and_delete_rejected(&pool, "oss_verdict.artifacts", "kind").await;
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn evidence_has_no_decision_column(pool: sqlx::PgPool) {
    // Role separation: the acceptance decision lives only on `verdicts`.
    // A producer writing Evidence cannot record a verdict through that path,
    // because `evidence` has no `decision` column.
    let has_decision: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns
         WHERE table_schema = 'oss_verdict' AND table_name = 'evidence'
           AND column_name = 'decision')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!has_decision, "evidence must not have a decision column");

    // The decision column does live on `verdicts`, confirming the asymmetry.
    let verdict_has_decision: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns
         WHERE table_schema = 'oss_verdict' AND table_name = 'verdicts'
           AND column_name = 'decision')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(verdict_has_decision, "verdicts must carry the decision");
}
