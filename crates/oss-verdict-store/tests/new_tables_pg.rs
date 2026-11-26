//! Store methods round-trip on the obligation, attempt, artifact, evidence and
//! verdict tables, and a verdict's identity, which includes its environment, is
//! unique. Insert-only behaviour is covered by
//! contract/tests/c10_verdict_immutability.rs. Needs Postgres via DATABASE_URL.
use oss_verdict_store::pg::MIGRATOR;
use oss_verdict_store::{
    ContractKey, EvidenceFilter, NewArtifact, NewAttempt, NewContract, NewEvidence, NewOutcome,
    NewRun, NewVerdict, OutcomeLabel, OutcomeSource, PgStore, Redo, Store, StoreError,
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
async fn new_tables_round_trip(pool: sqlx::PgPool) {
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
        .insert_verdict(verdict(c.id, "env_4", vec![e.id]))
        .await
        .unwrap();
    let got = s
        .get_verdict(
            &contract().key,
            "sha256:deadbeef",
            "env_4",
            "oss-verdict-evaluator-1",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.id, v.id);
    assert_eq!(got.verdict.environment_id, "env_4");
    assert_eq!(got.verdict.decision, "accept");
    assert_eq!(got.verdict.obligations.len(), 1);
    assert_eq!(got.verdict.obligations[0].state, "supported");
}

fn verdict(contract_id: i64, env: &str, evidence_ids: Vec<i64>) -> NewVerdict {
    NewVerdict {
        contract_id,
        contract_version: 1,
        artifact_digest: "sha256:deadbeef".into(),
        environment_id: env.into(),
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
            evidence_ids,
            reason: Some("fresh pass".into()),
        }],
    }
}

async fn verdict_in(s: &PgStore, env: &str) -> Option<i64> {
    s.get_verdict(
        &contract().key,
        "sha256:deadbeef",
        env,
        "oss-verdict-evaluator-1",
    )
    .await
    .unwrap()
    .map(|v| {
        assert_eq!(v.verdict.environment_id, env);
        v.id
    })
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn verdict_identity_includes_environment(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool.clone());
    let c = s.insert_contract(contract()).await.unwrap();

    // Same contract version, artifact and evaluator, two environments: two
    // verdicts, each read back at its own environment.
    let a = s
        .insert_verdict(verdict(c.id, "env_a", vec![]))
        .await
        .unwrap();
    let b = s
        .insert_verdict(verdict(c.id, "env_b", vec![]))
        .await
        .unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(verdict_in(&s, "env_a").await, Some(a.id));
    assert_eq!(verdict_in(&s, "env_b").await, Some(b.id));
    assert_eq!(verdict_in(&s, "env_c").await, None);

    // The same environment twice is a conflict.
    assert!(s
        .insert_verdict(verdict(c.id, "env_a", vec![]))
        .await
        .is_err_and(|e| matches!(e, StoreError::Conflict(_))));

    // A verdict must name its environment, through the store or around it.
    assert!(s
        .insert_verdict(verdict(c.id, "", vec![]))
        .await
        .is_err_and(|e| matches!(e, StoreError::Conflict(_))));
    let raw = sqlx::query(
        "INSERT INTO oss_verdict.verdicts
             (contract_id, contract_version, artifact_digest, evaluator_version, decision,
              runner_id, tenant_id, principal_issuer, principal_subject)
         VALUES ($1, 1, 'sha256:other', 'oss-verdict-evaluator-1', 'reject', 'r', 'org_1',
                 'iss', 'sub')",
    )
    .bind(c.id)
    .execute(&pool)
    .await;
    assert!(raw.is_err(), "a verdict without an environment was stored");
}

/// Verdicts issued before the environment was part of their identity survive
/// the migration unchanged, and do not block judging the same files again.
#[sqlx::test(migrations = false)]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn migration_10_keeps_existing_verdicts(pool: sqlx::PgPool) {
    // Apply migrations 1 to 9 only, from a copy of their files.
    let dir = std::env::temp_dir().join(format!(
        "oss-verdict-migrations-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if name.as_str() < "0010" {
            std::fs::copy(&path, dir.join(&name)).unwrap();
        }
    }
    sqlx::migrate::Migrator::new(dir.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();

    let s = PgStore::from_pool(pool.clone());
    let c = s.insert_contract(contract()).await.unwrap();
    for (decision, scope) in [
        ("accept", "'{\"artifact\": \"sha256:deadbeef\"}'"),
        ("reject", "NULL"),
    ] {
        sqlx::query(&format!(
            "INSERT INTO oss_verdict.verdicts
                 (contract_id, contract_version, artifact_digest, evaluator_version, decision,
                  accepted_scope, runner_id, tenant_id, principal_issuer, principal_subject)
             VALUES ($1, 1, 'sha256:{decision}', 'oss-verdict-evaluator-1', '{decision}',
                     {scope}, 'r', 'org_1', 'iss', 'sub')"
        ))
        .bind(c.id)
        .execute(&pool)
        .await
        .unwrap();
    }
    let rows = |pool: sqlx::PgPool| async move {
        sqlx::query_scalar::<_, serde_json::Value>(
            // Less the columns later migrations added.
            "SELECT to_jsonb(v) - 'environment_id' - 'revision' - 'revises' - 'redo_reason'
                 - 'attempt_id'
             FROM oss_verdict.verdicts v ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let before = rows(pool.clone()).await;
    assert_eq!(before.len(), 2);

    MIGRATOR.run(&pool).await.unwrap();
    assert_eq!(s.migration_version().await.unwrap(), Some(14));
    assert_eq!(
        rows(pool.clone()).await,
        before,
        "existing verdicts changed"
    );
    let unnamed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oss_verdict.verdicts WHERE environment_id IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(unnamed, 2);

    // Those verdicts stay readable, with no environment (reading one used to
    // fail), and an accepted one can still record what happened to its work.
    let old: i64 = sqlx::query_scalar(
        "SELECT id FROM oss_verdict.verdicts WHERE decision = 'accept' ORDER BY id LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let read = s.get_verdict_by_id("org_1", old).await.unwrap().unwrap();
    assert_eq!(read.verdict.environment_id, "");
    assert_eq!(read.verdict.decision, "accept");
    s.insert_outcome(NewOutcome {
        tenant_id: "org_1".into(),
        verdict_id: old,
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
    assert_eq!(s.outcomes_for_verdict("org_1", old).await.unwrap().len(), 1);

    // The same files can be judged again, now in a named environment.
    let mut again = verdict(c.id, "env_a", vec![]);
    again.artifact_digest = "sha256:accept".into();
    let v = s.insert_verdict(again).await.unwrap();
    let got = s
        .get_verdict(
            &contract().key,
            "sha256:accept",
            "env_a",
            "oss-verdict-evaluator-1",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.id, v.id);
}

/// Verdicts issued before they had revisions (schema 11) survive the
/// migration unchanged, read as revision 1, and can be redone; verdicts and
/// their rows stay insert-only.
#[sqlx::test(migrations = false)]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn migration_12_keeps_existing_verdicts(pool: sqlx::PgPool) {
    // Apply the migrations below `next` only, from a copy of their files.
    let migrate_below = |next: &'static str| {
        let pool = pool.clone();
        async move {
            let dir = tempfile::tempdir().unwrap();
            let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
            for entry in std::fs::read_dir(&src).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                if name.as_str() < next {
                    std::fs::copy(&path, dir.path().join(&name)).unwrap();
                }
            }
            sqlx::migrate::Migrator::new(dir.path())
                .await
                .unwrap()
                .run(&pool)
                .await
                .unwrap();
        }
    };
    // A verdict from before environments were recorded (schema 9), which has
    // none.
    migrate_below("0010").await;
    let s = PgStore::from_pool(pool.clone());
    let c = s.insert_contract(contract()).await.unwrap();
    sqlx::query(
        "INSERT INTO oss_verdict.verdicts
             (contract_id, contract_version, artifact_digest, evaluator_version, decision,
              runner_id, tenant_id, principal_issuer, principal_subject)
         VALUES ($1, 1, 'sha256:unnamed', 'oss-verdict-evaluator-1', 'reject', 'r', 'org_1',
                 'iss', 'sub')",
    )
    .bind(c.id)
    .execute(&pool)
    .await
    .unwrap();
    // And one as schema 11 stored it, with a row and an outcome.
    migrate_below("0012").await;
    let old: i64 = sqlx::query_scalar(
        "INSERT INTO oss_verdict.verdicts
             (contract_id, contract_version, artifact_digest, evaluator_version, decision,
              accepted_scope, runner_id, tenant_id, principal_issuer, principal_subject,
              environment_id)
         VALUES ($1, 1, 'sha256:deadbeef', 'oss-verdict-evaluator-1', 'accept', '{}', 'r',
                 'org_1', 'iss', 'sub', 'env_4')
         RETURNING id",
    )
    .bind(c.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO oss_verdict.verdict_obligations (verdict_id, tenant_id, obligation_id, state)
         VALUES ($1, 'org_1', 'o1', 'supported')",
    )
    .bind(old)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO oss_verdict.outcomes
             (tenant_id, verdict_id, label, source, principal_issuer, principal_subject)
         VALUES ('org_1', $1, 'boomerang', 'manual', 'i', 's')",
    )
    .bind(old)
    .execute(&pool)
    .await
    .unwrap();
    let rows = |pool: sqlx::PgPool| async move {
        sqlx::query_scalar::<_, serde_json::Value>(
            // Less the columns later migrations added.
            "SELECT to_jsonb(v) - 'revision' - 'revises' - 'redo_reason' - 'attempt_id'
             FROM oss_verdict.verdicts v ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let before = rows(pool.clone()).await;
    assert_eq!(before.len(), 2);

    MIGRATOR.run(&pool).await.unwrap();
    assert_eq!(s.migration_version().await.unwrap(), Some(14));
    assert_eq!(
        rows(pool.clone()).await,
        before,
        "existing verdicts changed"
    );
    let first: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oss_verdict.verdicts
         WHERE revision = 1 AND revises IS NULL AND redo_reason IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(first, 2, "every existing verdict is revision 1");

    let newest = || async {
        s.get_verdict(
            &contract().key,
            "sha256:deadbeef",
            "env_4",
            "oss-verdict-evaluator-1",
        )
        .await
        .unwrap()
        .unwrap()
    };
    let read = newest().await;
    assert_eq!((read.id, read.revision, read.revises), (old, 1, None));
    assert_eq!(read.verdict.obligations.len(), 1);
    assert_eq!(s.outcomes_for_verdict("org_1", old).await.unwrap().len(), 1);

    // The old verdict can be redone; a plain run of its files cannot be
    // recorded.
    let run = |attempt_id: &str, redo: Option<Redo>| NewRun {
        attempt: NewAttempt {
            id: attempt_id.into(),
            ..attempt(c.id)
        },
        artifact: artifact(),
        evidence: vec![NewEvidence {
            attempt_id: attempt_id.into(),
            ..evidence(c.id)
        }],
        verdict: NewVerdict {
            decision: "reject".into(),
            accepted_scope: None,
            ..verdict(c.id, "env_4", vec![])
        },
        weighed: vec![vec![0]],
        redo,
        work: Default::default(),
    };
    assert!(s
        .record_run(run("plain", None))
        .await
        .is_err_and(|e| matches!(e, StoreError::Conflict(_))));
    let redone = s
        .record_run(run(
            "redo",
            Some(Redo {
                revises: old,
                reason: "the database was down".into(),
            }),
        ))
        .await
        .unwrap()
        .verdict;
    assert_eq!(
        (redone.revision, redone.revises, redone.redo_reason.clone()),
        (2, Some(old), Some("the database was down".into()))
    );
    assert_eq!(newest().await, redone);

    // A revision is shaped by the table too: only a later one revises, with
    // a reason, a verdict of its own organization.
    for (revision, revises, reason) in [
        (2, "NULL", "NULL"),
        (3, "NULL", "'why'"),
        (3, "999999", "'why'"),
        (1, &*old.to_string(), "'why'"),
        (0, "NULL", "NULL"),
    ] {
        let raw = sqlx::query(&format!(
            "INSERT INTO oss_verdict.verdicts
                 (contract_id, contract_version, artifact_digest, evaluator_version, decision,
                  runner_id, tenant_id, principal_issuer, principal_subject, environment_id,
                  revision, revises, redo_reason)
             VALUES ($1, 1, 'sha256:deadbeef', 'oss-verdict-evaluator-1', 'reject', 'r',
                     'org_1', 'iss', 'sub', 'env_4', {revision}, {revises}, {reason})"
        ))
        .bind(c.id)
        .execute(&pool)
        .await;
        assert!(
            raw.is_err(),
            "revision {revision} revising {revises} for {reason} was stored"
        );
    }
    for statement in [
        "UPDATE oss_verdict.verdicts SET runner_id = 'x'",
        "DELETE FROM oss_verdict.verdicts",
        "UPDATE oss_verdict.verdict_obligations SET reason = 'x'",
        "DELETE FROM oss_verdict.verdict_obligations",
    ] {
        assert!(
            sqlx::query(statement).execute(&pool).await.is_err(),
            "{statement} was allowed"
        );
    }
}
