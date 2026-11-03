//! Tenant (organization) isolation on the attempt, artifact, evidence and verdict tables, against MemStore. The
//! tenant key is the organization: the same artifact digest registered by two
//! organizations stays separate, and evidence in one organization can never bind
//! an attempt or artifact owned by another. See the PgStore mirror in
//! `tenant_isolation_pg.rs`.
use oss_verdict_store::{
    ContractKey, MemStore, NewArtifact, NewAttempt, NewContract, NewEvidence, Store, StoreError,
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

#[allow(clippy::too_many_arguments)]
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

#[tokio::test]
async fn same_digest_two_orgs_stays_separate() {
    let s = MemStore::new();
    let a = s.insert_contract(contract("org_a")).await.unwrap();
    let b = s.insert_contract(contract("org_b")).await.unwrap();
    // The same digest in two organizations is two separate artifacts, not a
    // conflict.
    s.insert_artifact(artifact("org_a", "sha256:same"))
        .await
        .unwrap();
    s.insert_artifact(artifact("org_b", "sha256:same"))
        .await
        .unwrap();
    // Re-registering within the same organization is still a conflict.
    assert!(matches!(
        s.insert_artifact(artifact("org_a", "sha256:same")).await,
        Err(StoreError::Conflict(_))
    ));

    // Each organization can attach evidence against its own copy of the digest.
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

#[tokio::test]
async fn evidence_cannot_bind_another_orgs_attempt() {
    let s = MemStore::new();
    let a = s.insert_contract(contract("org_a")).await.unwrap();
    let b = s.insert_contract(contract("org_b")).await.unwrap();
    s.insert_attempt(attempt("org_a", "at_a", a.id))
        .await
        .unwrap();
    s.insert_artifact(artifact("org_b", "sha256:b"))
        .await
        .unwrap();

    // org_b evidence pointing at org_a's attempt id is rejected.
    assert!(matches!(
        s.insert_evidence(evidence("org_b", b.id, "at_a", "sha256:b"))
            .await,
        Err(StoreError::Conflict(_))
    ));
}

#[tokio::test]
async fn evidence_cannot_bind_another_orgs_artifact() {
    let s = MemStore::new();
    let a = s.insert_contract(contract("org_a")).await.unwrap();
    let b = s.insert_contract(contract("org_b")).await.unwrap();
    s.insert_attempt(attempt("org_b", "at_b", b.id))
        .await
        .unwrap();
    // Only org_a registers this digest.
    s.insert_artifact(artifact("org_a", "sha256:only_a"))
        .await
        .unwrap();
    let _ = a;

    // org_b evidence pointing at org_a's artifact digest is rejected.
    assert!(matches!(
        s.insert_evidence(evidence("org_b", b.id, "at_b", "sha256:only_a"))
            .await,
        Err(StoreError::Conflict(_))
    ));
}
