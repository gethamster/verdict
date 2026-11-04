//! Tenant (organization) isolation on the attempt, artifact, evidence and verdict tables, against Postgres. Mirrors
//! `tenant_isolation_mem.rs` but exercises the composite primary/foreign keys in
//! the migrations. Needs Postgres:
//! DATABASE_URL=postgres://... cargo test -p oss-verdict-store -- --ignored
use oss_verdict_store::pg::MIGRATOR;
use oss_verdict_store::{
    ContractKey, NewArtifact, NewAttempt, NewContract, NewEvidence, PgStore, Store, StoreError,
};

fn contract(tenant: &str) -> NewContract {
    NewContract {
        key: ContractKey {
            tenant: tenant.into(),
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

fn attempt(tenant: &str, id: &str, contract_id: i64) -> NewAttempt {
    NewAttempt {
        id: id.into(),
        thread_id: "x".into(),
        contract_id,
        tenant_id: tenant.into(),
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

fn artifact(tenant: &str, digest: &str) -> NewArtifact {
    NewArtifact {
        artifact_digest: digest.into(),
        kind: "git_tree".into(),
        reference: None,
        thread_id: "x".into(),
        tenant_id: tenant.into(),
        principal_issuer: "iss".into(),
        principal_subject: "sub".into(),
    }
}

fn evidence(tenant: &str, contract_id: i64, attempt_id: &str, digest: &str) -> NewEvidence {
    NewEvidence {
        contract_id,
        obligation_id: "o1".into(),
        attempt_id: attempt_id.into(),
        artifact_digest: digest.into(),
        environment_id: Some("env_4".into()),
        procedure_id: Some("chk".into()),
        procedure_version: None,
        producer_identity: None,
        tenant_id: tenant.into(),
        principal_issuer: "iss".into(),
        principal_subject: "sub".into(),
        check_run_id: None,
        observation: serde_json::json!({"result": "pass"}),
        limitations: vec![],
        collection_status: "complete".into(),
        artifact_match: true,
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn same_digest_two_orgs_stays_separate(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool.clone());
    let a = s.insert_contract(contract("org_a")).await.unwrap();
    let b = s.insert_contract(contract("org_b")).await.unwrap();

    s.insert_artifact(artifact("org_a", "sha256:same"))
        .await
        .unwrap();
    s.insert_artifact(artifact("org_b", "sha256:same"))
        .await
        .unwrap();
    // Two distinct rows share the digest, one per organization.
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oss_verdict.artifacts WHERE artifact_digest = 'sha256:same'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 2, "same digest in two orgs is two rows");
    // Re-registering within the same organization is a conflict.
    assert!(matches!(
        s.insert_artifact(artifact("org_a", "sha256:same")).await,
        Err(StoreError::Conflict(_))
    ));

    // Each organization attaches evidence against its own copy.
    s.insert_attempt(attempt("org_a", "at_a", a.id))
        .await
        .unwrap();
    s.insert_attempt(attempt("org_b", "at_b", b.id))
        .await
        .unwrap();
    s.insert_evidence(evidence("org_a", a.id, "at_a", "sha256:same"))
        .await
        .unwrap();
    s.insert_evidence(evidence("org_b", b.id, "at_b", "sha256:same"))
        .await
        .unwrap();
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn evidence_cannot_bind_another_orgs_attempt(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool);
    let a = s.insert_contract(contract("org_a")).await.unwrap();
    let b = s.insert_contract(contract("org_b")).await.unwrap();
    s.insert_attempt(attempt("org_a", "at_a", a.id))
        .await
        .unwrap();
    s.insert_artifact(artifact("org_b", "sha256:b"))
        .await
        .unwrap();

    // org_b evidence pointing at org_a's attempt id trips the composite FK.
    assert!(matches!(
        s.insert_evidence(evidence("org_b", b.id, "at_a", "sha256:b"))
            .await,
        Err(StoreError::Conflict(_))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn evidence_cannot_bind_another_orgs_artifact(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool);
    let _a = s.insert_contract(contract("org_a")).await.unwrap();
    let b = s.insert_contract(contract("org_b")).await.unwrap();
    s.insert_attempt(attempt("org_b", "at_b", b.id))
        .await
        .unwrap();
    // Only org_a registers this digest.
    s.insert_artifact(artifact("org_a", "sha256:only_a"))
        .await
        .unwrap();

    // org_b evidence pointing at org_a's artifact digest trips the composite FK.
    assert!(matches!(
        s.insert_evidence(evidence("org_b", b.id, "at_b", "sha256:only_a"))
            .await,
        Err(StoreError::Conflict(_))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn attempt_cannot_bind_another_orgs_contract(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool);
    let a = s.insert_contract(contract("org_a")).await.unwrap();
    assert!(matches!(
        s.insert_attempt(attempt("org_b", "at", a.id)).await,
        Err(StoreError::Conflict(_))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn same_attempt_id_two_orgs_reads_back_per_org(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool);
    let a = s.insert_contract(contract("org_a")).await.unwrap();
    let b = s.insert_contract(contract("org_b")).await.unwrap();
    s.insert_attempt(attempt("org_a", "at", a.id))
        .await
        .unwrap();
    s.insert_attempt(attempt("org_b", "at", b.id))
        .await
        .unwrap();
    for (tenant, id) in [("org_a", a.id), ("org_b", b.id)] {
        let got = s.get_attempt(tenant, "at").await.unwrap().unwrap();
        assert_eq!(got.attempt.contract_id, id);
    }
    assert!(s.get_attempt("org_c", "at").await.unwrap().is_none());
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn evidence_attempt_must_belong_to_the_same_contract(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool);
    let c1 = s.insert_contract(contract("org_a")).await.unwrap();
    let mut other = contract("org_a");
    other.key.version = 2;
    let c2 = s.insert_contract(other).await.unwrap();
    s.insert_attempt(attempt("org_a", "at", c1.id))
        .await
        .unwrap();
    s.insert_artifact(artifact("org_a", "sha256:a"))
        .await
        .unwrap();
    assert!(matches!(
        s.insert_evidence(evidence("org_a", c2.id, "at", "sha256:a"))
            .await,
        Err(StoreError::Conflict(_))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn evidence_check_run_must_belong_to_the_same_contract(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool.clone());
    let a = s.insert_contract(contract("org_a")).await.unwrap();
    let b = s.insert_contract(contract("org_b")).await.unwrap();
    let run_a: i64 = sqlx::query_scalar(
        "INSERT INTO oss_verdict.check_runs (contract_id, head_commit, check_id, verdict, runner_id)
         VALUES ($1, 'h', 'chk', 'pass', 'r') RETURNING id",
    )
    .bind(a.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    s.insert_attempt(attempt("org_b", "at", b.id))
        .await
        .unwrap();
    s.insert_artifact(artifact("org_b", "sha256:b"))
        .await
        .unwrap();
    let mut e = evidence("org_b", b.id, "at", "sha256:b");
    e.check_run_id = Some(run_a);
    assert!(matches!(
        s.insert_evidence(e).await,
        Err(StoreError::Conflict(_))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn database_refuses_malformed_evidence_and_scope(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool.clone());
    let c = s.insert_contract(contract("org_a")).await.unwrap();
    s.insert_attempt(attempt("org_a", "at", c.id))
        .await
        .unwrap();
    s.insert_artifact(artifact("org_a", "sha256:a"))
        .await
        .unwrap();
    let mut bad = evidence("org_a", c.id, "at", "sha256:a");
    bad.collection_status = "Complete".into();
    assert!(s.insert_evidence(bad).await.is_err(), "collection_status");
    let mut bad = evidence("org_a", c.id, "at", "sha256:a");
    bad.observation = serde_json::json!({"result": "FAIL"});
    assert!(s.insert_evidence(bad).await.is_err(), "result");

    // accepted_scope is set exactly when the decision is accept. Each row is
    // otherwise valid, so the scope rule is what refuses it.
    let insert = |env: &'static str, decision: &'static str, scope: Option<serde_json::Value>| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "INSERT INTO oss_verdict.verdicts (contract_id, contract_version, artifact_digest,
                     environment_id, evaluator_version, decision, accepted_scope, runner_id,
                     tenant_id, principal_issuer, principal_subject)
                 VALUES ($1, 1, 'sha256:a', $2, 'e', $3, $4, 'r', 'org_a', 'i', 's')",
            )
            .bind(c.id)
            .bind(env)
            .bind(decision)
            .bind(scope)
            .execute(&pool)
            .await
        }
    };
    for (env, decision, scope) in [
        ("env_1", "accept", None),
        ("env_2", "reject", Some(serde_json::json!({}))),
    ] {
        let err = insert(env, decision, scope).await.unwrap_err().to_string();
        assert!(
            err.contains("verdicts_scope_iff_accept"),
            "{decision} with mismatched scope: {err}"
        );
    }
    insert("env_3", "reject", None)
        .await
        .expect("a reject without a scope is valid");
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn refused_evidence_leaves_no_artifact(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool.clone());
    let c = s.insert_contract(contract("org_a")).await.unwrap();
    // No attempt registered, so the evidence row is refused by its foreign key.
    let r = s
        .attach_evidence(
            artifact("org_a", "sha256:a"),
            evidence("org_a", c.id, "missing", "sha256:a"),
        )
        .await;
    assert!(matches!(r, Err(StoreError::Conflict(_))));
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM oss_verdict.artifacts")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0, "the artifact insert rolled back with the evidence");

    // With the attempt in place, attaching twice keeps one artifact row.
    s.insert_attempt(attempt("org_a", "at", c.id))
        .await
        .unwrap();
    for _ in 0..2 {
        s.attach_evidence(
            artifact("org_a", "sha256:a"),
            evidence("org_a", c.id, "at", "sha256:a"),
        )
        .await
        .unwrap();
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM oss_verdict.artifacts")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
}
