//! sqlx Postgres implementation (skeleton). Uses runtime queries so the
//! crate builds without a live database.

use crate::canon::{EventFact, SpanFact};
use crate::fact::{Checkpoint, FactStore, SpanConflict, UpsertOutcome};
use crate::{
    ContractKey, EvidenceFilter, IdemClaim, NewArtifact, NewAttempt, NewContract, NewEvidence,
    NewVerdict, Store, StoreError, StoredArtifact, StoredAttempt, StoredContract, StoredEvidence,
    StoredVerdict, VerdictObligationRow,
};
use async_trait::async_trait;
use sqlx::{postgres::PgPoolOptions, PgPool, Row};

/// Embedded numbered migrations (`migrations/NNNN_*.sql`).
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

#[derive(Clone)]
pub struct PgStore {
    pool: PgPool,
}

fn unavailable(e: sqlx::Error) -> StoreError {
    StoreError::Unavailable(e.to_string())
}

/// A write that trips an integrity constraint (unique identity, FK, check) is a
/// client-side `Conflict`, not a store outage; anything else is `Unavailable`.
fn write_err(e: sqlx::Error) -> StoreError {
    match e.as_database_error() {
        Some(db) => StoreError::Conflict(db.message().to_string()),
        None => StoreError::Unavailable(e.to_string()),
    }
}

fn contract_from_row(r: &sqlx::postgres::PgRow) -> Result<StoredContract, StoreError> {
    Ok(StoredContract {
        id: r.try_get("id").map_err(unavailable)?,
        contract: NewContract {
            key: ContractKey {
                tenant: r.try_get("tenant_id").map_err(unavailable)?,
                project: r.try_get("project_id").map_err(unavailable)?,
                thread: r.try_get("thread_id").map_err(unavailable)?,
                version: r.try_get::<i32, _>("version").map_err(unavailable)? as u32,
            },
            digest: r.try_get("digest").map_err(unavailable)?,
            author_model: r.try_get("author_model").map_err(unavailable)?,
            checks: r.try_get("checks").map_err(unavailable)?,
            decision_refs: r.try_get("decision_refs").map_err(unavailable)?,
            content_hashes: r.try_get("content_hashes").map_err(unavailable)?,
        },
        obligations: r.try_get("obligations").map_err(unavailable)?,
        frozen_at: r.try_get("frozen_at").map_err(unavailable)?,
    })
}

fn attempt_from_row(r: &sqlx::postgres::PgRow) -> Result<StoredAttempt, StoreError> {
    Ok(StoredAttempt {
        attempt: NewAttempt {
            id: r.try_get("id").map_err(unavailable)?,
            thread_id: r.try_get("thread_id").map_err(unavailable)?,
            contract_id: r.try_get("contract_id").map_err(unavailable)?,
            tenant_id: r.try_get("tenant_id").map_err(unavailable)?,
            project_id: r.try_get("project_id").map_err(unavailable)?,
            principal_issuer: r.try_get("principal_issuer").map_err(unavailable)?,
            principal_subject: r.try_get("principal_subject").map_err(unavailable)?,
            model_provider: r.try_get("model_provider").map_err(unavailable)?,
            model_version: r.try_get("model_version").map_err(unavailable)?,
            generation_settings: r.try_get("generation_settings").map_err(unavailable)?,
            toolset_version: r.try_get("toolset_version").map_err(unavailable)?,
            shim_policy_version: r.try_get("shim_policy_version").map_err(unavailable)?,
            active_shims: r.try_get("active_shims").map_err(unavailable)?,
            environment_id: r.try_get("environment_id").map_err(unavailable)?,
            input_artifact_digest: r.try_get("input_artifact_digest").map_err(unavailable)?,
            budget: r.try_get("budget").map_err(unavailable)?,
        },
        started_at: r.try_get("started_at").map_err(unavailable)?,
    })
}

fn evidence_from_row(r: &sqlx::postgres::PgRow) -> Result<StoredEvidence, StoreError> {
    Ok(StoredEvidence {
        id: r.try_get("id").map_err(unavailable)?,
        evidence: NewEvidence {
            contract_id: r.try_get("contract_id").map_err(unavailable)?,
            obligation_id: r.try_get("obligation_id").map_err(unavailable)?,
            attempt_id: r.try_get("attempt_id").map_err(unavailable)?,
            artifact_digest: r.try_get("artifact_digest").map_err(unavailable)?,
            environment_id: r.try_get("environment_id").map_err(unavailable)?,
            procedure_id: r.try_get("procedure_id").map_err(unavailable)?,
            procedure_version: r.try_get("procedure_version").map_err(unavailable)?,
            producer_identity: r.try_get("producer_identity").map_err(unavailable)?,
            tenant_id: r.try_get("tenant_id").map_err(unavailable)?,
            principal_issuer: r.try_get("principal_issuer").map_err(unavailable)?,
            principal_subject: r.try_get("principal_subject").map_err(unavailable)?,
            check_run_id: r.try_get("check_run_id").map_err(unavailable)?,
            observation: r.try_get("observation").map_err(unavailable)?,
            limitations: r.try_get("limitations").map_err(unavailable)?,
            collection_status: r.try_get("collection_status").map_err(unavailable)?,
            artifact_match: r.try_get("artifact_match").map_err(unavailable)?,
        },
        collected_at: r.try_get("collected_at").map_err(unavailable)?,
    })
}

impl PgStore {
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .acquire_timeout(std::time::Duration::from_secs(3))
            .connect_lazy(url)
            .map_err(unavailable)?;
        Ok(Self { pool })
    }

    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn migrate(&self) -> Result<(), StoreError> {
        MIGRATOR
            .run(&self.pool)
            .await
            .map_err(|e| StoreError::Unavailable(e.to_string()))
    }
}

#[async_trait]
impl Store for PgStore {
    async fn ping(&self) -> Result<(), StoreError> {
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map(|_| ())
            .map_err(unavailable)
    }

    async fn migration_version(&self) -> Result<Option<i64>, StoreError> {
        let row = sqlx::query("SELECT max(version) AS v FROM _sqlx_migrations WHERE success")
            .fetch_one(&self.pool)
            .await
            .map_err(unavailable)?;
        row.try_get::<Option<i64>, _>("v").map_err(unavailable)
    }

    async fn insert_contract_with_obligations(
        &self,
        c: NewContract,
        obligations: serde_json::Value,
    ) -> Result<StoredContract, StoreError> {
        let row = sqlx::query(
            "INSERT INTO oss_verdict.eval_contracts
                 (tenant_id, project_id, thread_id, version, digest, author_model,
                  checks, obligations, decision_refs, content_hashes)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
             RETURNING id, tenant_id, project_id, thread_id, version, digest, author_model,
                       checks, obligations, decision_refs, content_hashes, frozen_at",
        )
        .bind(&c.key.tenant)
        .bind(&c.key.project)
        .bind(&c.key.thread)
        .bind(c.key.version as i32)
        .bind(&c.digest)
        .bind(&c.author_model)
        .bind(&c.checks)
        .bind(&obligations)
        .bind(&c.decision_refs)
        .bind(&c.content_hashes)
        .fetch_one(&self.pool)
        .await
        .map_err(write_err)?;
        contract_from_row(&row)
    }

    async fn get_contract(&self, k: &ContractKey) -> Result<Option<StoredContract>, StoreError> {
        let row = sqlx::query(
            "SELECT id, tenant_id, project_id, thread_id, version, digest, author_model,
                    checks, obligations, decision_refs, content_hashes, frozen_at
             FROM oss_verdict.eval_contracts
             WHERE tenant_id=$1 AND project_id=$2 AND thread_id=$3 AND version=$4",
        )
        .bind(&k.tenant)
        .bind(&k.project)
        .bind(&k.thread)
        .bind(k.version as i32)
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?;
        row.map(|r| contract_from_row(&r)).transpose()
    }

    async fn get_contract_by_id(
        &self,
        tenant_id: &str,
        id: i64,
    ) -> Result<Option<StoredContract>, StoreError> {
        let row = sqlx::query(
            "SELECT id, tenant_id, project_id, thread_id, version, digest, author_model,
                    checks, obligations, decision_refs, content_hashes, frozen_at
             FROM oss_verdict.eval_contracts WHERE tenant_id=$1 AND id=$2",
        )
        .bind(tenant_id)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?;
        row.map(|r| contract_from_row(&r)).transpose()
    }

    async fn insert_attempt(&self, a: NewAttempt) -> Result<StoredAttempt, StoreError> {
        let row = sqlx::query(
            "INSERT INTO oss_verdict.attempts
                 (id, thread_id, contract_id, tenant_id, project_id, principal_issuer,
                  principal_subject, model_provider, model_version, generation_settings,
                  toolset_version, shim_policy_version, active_shims, environment_id,
                  input_artifact_digest, budget)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)
             RETURNING id, thread_id, contract_id, tenant_id, project_id, principal_issuer,
                       principal_subject, model_provider, model_version, generation_settings,
                       toolset_version, shim_policy_version, active_shims, environment_id,
                       input_artifact_digest, budget, started_at",
        )
        .bind(&a.id)
        .bind(&a.thread_id)
        .bind(a.contract_id)
        .bind(&a.tenant_id)
        .bind(&a.project_id)
        .bind(&a.principal_issuer)
        .bind(&a.principal_subject)
        .bind(&a.model_provider)
        .bind(&a.model_version)
        .bind(&a.generation_settings)
        .bind(&a.toolset_version)
        .bind(&a.shim_policy_version)
        .bind(&a.active_shims)
        .bind(&a.environment_id)
        .bind(&a.input_artifact_digest)
        .bind(&a.budget)
        .fetch_one(&self.pool)
        .await
        .map_err(write_err)?;
        attempt_from_row(&row)
    }

    async fn get_attempt(
        &self,
        tenant_id: &str,
        id: &str,
    ) -> Result<Option<StoredAttempt>, StoreError> {
        let row = sqlx::query(
            "SELECT id, thread_id, contract_id, tenant_id, project_id, principal_issuer,
                    principal_subject, model_provider, model_version, generation_settings,
                    toolset_version, shim_policy_version, active_shims, environment_id,
                    input_artifact_digest, budget, started_at
             FROM oss_verdict.attempts WHERE tenant_id=$1 AND id=$2",
        )
        .bind(tenant_id)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?;
        row.map(|r| attempt_from_row(&r)).transpose()
    }

    async fn insert_artifact(&self, a: NewArtifact) -> Result<StoredArtifact, StoreError> {
        let recorded_at: chrono::DateTime<chrono::Utc> = sqlx::query(
            "INSERT INTO oss_verdict.artifacts
                 (artifact_digest, kind, ref, thread_id, tenant_id, principal_issuer, principal_subject)
             VALUES ($1,$2,$3,$4,$5,$6,$7)
             RETURNING recorded_at",
        )
        .bind(&a.artifact_digest)
        .bind(&a.kind)
        .bind(&a.reference)
        .bind(&a.thread_id)
        .bind(&a.tenant_id)
        .bind(&a.principal_issuer)
        .bind(&a.principal_subject)
        .fetch_one(&self.pool)
        .await
        .map_err(write_err)?
        .try_get("recorded_at")
        .map_err(unavailable)?;
        Ok(StoredArtifact {
            artifact: a,
            recorded_at,
        })
    }

    async fn insert_evidence(&self, e: NewEvidence) -> Result<StoredEvidence, StoreError> {
        let row = sqlx::query(
            "INSERT INTO oss_verdict.evidence
                 (contract_id, obligation_id, attempt_id, artifact_digest, environment_id,
                  procedure_id, procedure_version, producer_identity, tenant_id,
                  principal_issuer, principal_subject, check_run_id, observation, limitations,
                  collection_status, artifact_match)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)
             RETURNING id, contract_id, obligation_id, attempt_id, artifact_digest, environment_id,
                       procedure_id, procedure_version, producer_identity, tenant_id,
                       principal_issuer, principal_subject, check_run_id, observation, limitations,
                       collection_status, artifact_match, collected_at",
        )
        .bind(e.contract_id)
        .bind(&e.obligation_id)
        .bind(&e.attempt_id)
        .bind(&e.artifact_digest)
        .bind(&e.environment_id)
        .bind(&e.procedure_id)
        .bind(&e.procedure_version)
        .bind(&e.producer_identity)
        .bind(&e.tenant_id)
        .bind(&e.principal_issuer)
        .bind(&e.principal_subject)
        .bind(e.check_run_id)
        .bind(&e.observation)
        .bind(&e.limitations)
        .bind(&e.collection_status)
        .bind(e.artifact_match)
        .fetch_one(&self.pool)
        .await
        .map_err(write_err)?;
        evidence_from_row(&row)
    }

    async fn query_evidence(&self, f: &EvidenceFilter) -> Result<Vec<StoredEvidence>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, contract_id, obligation_id, attempt_id, artifact_digest, environment_id,
                    procedure_id, procedure_version, producer_identity, tenant_id,
                    principal_issuer, principal_subject, check_run_id, observation, limitations,
                    collection_status, artifact_match, collected_at
             FROM oss_verdict.evidence
             WHERE tenant_id=$1 AND contract_id=$2
               AND ($3::text IS NULL OR obligation_id=$3)
               AND ($4::text IS NULL OR artifact_digest=$4)
             ORDER BY id",
        )
        .bind(&f.tenant_id)
        .bind(f.contract_id)
        .bind(&f.obligation_id)
        .bind(&f.artifact_digest)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        rows.iter().map(evidence_from_row).collect()
    }

    async fn insert_verdict(&self, v: NewVerdict) -> Result<StoredVerdict, StoreError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let header = sqlx::query(
            "INSERT INTO oss_verdict.verdicts
                 (contract_id, contract_version, artifact_digest, evaluator_version, decision,
                  accepted_scope, limitations, next_action, runner_id, tenant_id,
                  principal_issuer, principal_subject)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
             RETURNING id, issued_at",
        )
        .bind(v.contract_id)
        .bind(v.contract_version)
        .bind(&v.artifact_digest)
        .bind(&v.evaluator_version)
        .bind(&v.decision)
        .bind(&v.accepted_scope)
        .bind(&v.limitations)
        .bind(&v.next_action)
        .bind(&v.runner_id)
        .bind(&v.tenant_id)
        .bind(&v.principal_issuer)
        .bind(&v.principal_subject)
        .fetch_one(&mut *tx)
        .await
        .map_err(write_err)?;
        let id: i64 = header.try_get("id").map_err(unavailable)?;
        let issued_at: chrono::DateTime<chrono::Utc> =
            header.try_get("issued_at").map_err(unavailable)?;
        for o in &v.obligations {
            sqlx::query(
                "INSERT INTO oss_verdict.verdict_obligations
                     (verdict_id, tenant_id, obligation_id, state, evidence_ids, reason)
                 VALUES ($1,$2,$3,$4,$5,$6)",
            )
            .bind(id)
            .bind(&v.tenant_id)
            .bind(&o.obligation_id)
            .bind(&o.state)
            .bind(&o.evidence_ids)
            .bind(&o.reason)
            .execute(&mut *tx)
            .await
            .map_err(write_err)?;
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(StoredVerdict {
            id,
            verdict: v,
            issued_at,
        })
    }

    async fn get_verdict(
        &self,
        key: &ContractKey,
        artifact_digest: &str,
        evaluator_version: &str,
    ) -> Result<Option<StoredVerdict>, StoreError> {
        let Some(header) = sqlx::query(
            "SELECT v.id, v.contract_id, v.contract_version, v.artifact_digest, v.evaluator_version,
                    v.decision, v.accepted_scope, v.limitations, v.next_action, v.runner_id,
                    v.tenant_id, v.principal_issuer, v.principal_subject, v.issued_at
             FROM oss_verdict.verdicts v
             JOIN oss_verdict.eval_contracts c ON c.id = v.contract_id
             WHERE c.tenant_id=$1 AND c.project_id=$2 AND c.thread_id=$3 AND c.version=$4
               AND v.artifact_digest=$5 AND v.evaluator_version=$6",
        )
        .bind(&key.tenant)
        .bind(&key.project)
        .bind(&key.thread)
        .bind(key.version as i32)
        .bind(artifact_digest)
        .bind(evaluator_version)
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?
        else {
            return Ok(None);
        };
        let id: i64 = header.try_get("id").map_err(unavailable)?;
        let obligations = sqlx::query(
            "SELECT obligation_id, state, evidence_ids, reason
             FROM oss_verdict.verdict_obligations WHERE verdict_id=$1 ORDER BY id",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?
        .iter()
        .map(|r| {
            Ok(VerdictObligationRow {
                obligation_id: r.try_get("obligation_id").map_err(unavailable)?,
                state: r.try_get("state").map_err(unavailable)?,
                evidence_ids: r.try_get("evidence_ids").map_err(unavailable)?,
                reason: r.try_get("reason").map_err(unavailable)?,
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
        Ok(Some(StoredVerdict {
            id,
            verdict: NewVerdict {
                contract_id: header.try_get("contract_id").map_err(unavailable)?,
                contract_version: header.try_get("contract_version").map_err(unavailable)?,
                artifact_digest: header.try_get("artifact_digest").map_err(unavailable)?,
                evaluator_version: header.try_get("evaluator_version").map_err(unavailable)?,
                decision: header.try_get("decision").map_err(unavailable)?,
                accepted_scope: header.try_get("accepted_scope").map_err(unavailable)?,
                limitations: header.try_get("limitations").map_err(unavailable)?,
                next_action: header.try_get("next_action").map_err(unavailable)?,
                runner_id: header.try_get("runner_id").map_err(unavailable)?,
                tenant_id: header.try_get("tenant_id").map_err(unavailable)?,
                principal_issuer: header.try_get("principal_issuer").map_err(unavailable)?,
                principal_subject: header.try_get("principal_subject").map_err(unavailable)?,
                obligations,
            },
            issued_at: header.try_get("issued_at").map_err(unavailable)?,
        }))
    }

    async fn idem_claim(&self, s: &str, k: &str, h: &str) -> Result<IdemClaim, StoreError> {
        // Claim atomically: a fresh (scope, key) inserts and returns New; an
        // existing one is compared on hash and completion status.
        let inserted = sqlx::query(
            "INSERT INTO oss_verdict.idempotency_keys (scope, key, request_hash)
             VALUES ($1,$2,$3) ON CONFLICT (scope, key) DO NOTHING",
        )
        .bind(s)
        .bind(k)
        .bind(h)
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;
        if inserted.rows_affected() == 1 {
            return Ok(IdemClaim::New);
        }
        let row = sqlx::query(
            "SELECT request_hash, status_code FROM oss_verdict.idempotency_keys
             WHERE scope=$1 AND key=$2",
        )
        .bind(s)
        .bind(k)
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?;
        let hash: String = row.try_get("request_hash").map_err(unavailable)?;
        let status: Option<i16> = row.try_get("status_code").map_err(unavailable)?;
        Ok(if hash != h {
            IdemClaim::Mismatch
        } else {
            match status {
                None => IdemClaim::InProgress,
                Some(st) => IdemClaim::Replay { status: st as u16 },
            }
        })
    }

    async fn idem_complete(&self, s: &str, k: &str, st: u16) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE oss_verdict.idempotency_keys
             SET status_code=$3, completed_at=now() WHERE scope=$1 AND key=$2",
        )
        .bind(s)
        .bind(k)
        .bind(st as i16)
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(())
    }

    async fn idem_release(&self, s: &str, k: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM oss_verdict.idempotency_keys WHERE scope=$1 AND key=$2")
            .bind(s)
            .bind(k)
            .execute(&self.pool)
            .await
            .map_err(unavailable)?;
        Ok(())
    }
}

/// Postgres-backed [`FactStore`]: the canonical dedup state for raw OTel.
#[derive(Clone)]
pub struct PgFactStore {
    pool: PgPool,
}

impl PgFactStore {
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .acquire_timeout(std::time::Duration::from_secs(3))
            .connect_lazy(url)
            .map_err(unavailable)?;
        Ok(Self { pool })
    }

    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl FactStore for PgFactStore {
    async fn upsert_span(&self, f: &SpanFact) -> Result<UpsertOutcome, StoreError> {
        // Insert-only: a redelivery no-ops here, a conflict is quarantined below.
        let done = sqlx::query(
            "INSERT INTO oss_verdict.span_facts (
                 trace_id, span_id, payload_hash, service_name, span_name, parent_span_id,
                 is_model_call, thread_id, run_id, step_id, agent_role, team_id, project_id,
                 model, input_tokens, output_tokens, cached_tokens, cost_usd, cost_source,
                 contract_id, check_id, verdict, confidence, idempotency_key,
                 start_unix_nano, end_unix_nano)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,
                     $20,$21,$22,$23,$24,$25,$26)
             ON CONFLICT (trace_id, span_id) DO NOTHING",
        )
        .bind(&f.trace_id)
        .bind(&f.span_id)
        .bind(&f.payload_hash)
        .bind(&f.service_name)
        .bind(&f.span_name)
        .bind(&f.parent_span_id)
        .bind(f.is_model_call)
        .bind(&f.thread_id)
        .bind(&f.run_id)
        .bind(&f.step_id)
        .bind(&f.agent_role)
        .bind(&f.team_id)
        .bind(&f.project_id)
        .bind(&f.model)
        .bind(f.input_tokens)
        .bind(f.output_tokens)
        .bind(f.cached_tokens)
        .bind(f.cost_usd)
        .bind(&f.cost_source)
        .bind(&f.contract_id)
        .bind(&f.check_id)
        .bind(&f.verdict)
        .bind(f.confidence)
        .bind(&f.idempotency_key)
        .bind(f.start_unix_nano)
        .bind(f.end_unix_nano)
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;

        if done.rows_affected() == 1 {
            return Ok(UpsertOutcome::Inserted);
        }
        // Already present: same payload is a harmless duplicate, a different
        // one is quarantined (never argMax-overwritten).
        let existing: String = sqlx::query(
            "SELECT payload_hash FROM oss_verdict.span_facts WHERE trace_id=$1 AND span_id=$2",
        )
        .bind(&f.trace_id)
        .bind(&f.span_id)
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?
        .try_get("payload_hash")
        .map_err(unavailable)?;
        if existing == f.payload_hash {
            return Ok(UpsertOutcome::DuplicateIdentical);
        }
        sqlx::query(
            "INSERT INTO oss_verdict.span_fact_conflicts
                 (trace_id, span_id, existing_payload_hash, conflicting_payload_hash, conflicting_payload)
             VALUES ($1,$2,$3,$4,$5)",
        )
        .bind(&f.trace_id)
        .bind(&f.span_id)
        .bind(&existing)
        .bind(&f.payload_hash)
        .bind(f.conflict_payload())
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(UpsertOutcome::Quarantined)
    }

    async fn upsert_event(&self, f: &EventFact) -> Result<UpsertOutcome, StoreError> {
        let done = sqlx::query(
            "INSERT INTO oss_verdict.event_facts (
                 event_id, trace_id, span_id, event_name, payload_hash, thread_id, team_id,
                 project_id, episode_id, event_type, actor, head_commit, contract_id, cites,
                 post_acceptance, digest, author_model, idempotency_key, time_unix_nano)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19)
             ON CONFLICT (event_id) DO NOTHING",
        )
        .bind(&f.event_id)
        .bind(&f.trace_id)
        .bind(&f.span_id)
        .bind(&f.event_name)
        .bind(&f.payload_hash)
        .bind(&f.thread_id)
        .bind(&f.team_id)
        .bind(&f.project_id)
        .bind(&f.episode_id)
        .bind(&f.event_type)
        .bind(&f.actor)
        .bind(&f.head_commit)
        .bind(&f.contract_id)
        .bind(&f.cites)
        .bind(f.post_acceptance)
        .bind(&f.digest)
        .bind(&f.author_model)
        .bind(&f.idempotency_key)
        .bind(f.time_unix_nano)
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;

        if done.rows_affected() == 1 {
            return Ok(UpsertOutcome::Inserted);
        }
        let existing: String =
            sqlx::query("SELECT payload_hash FROM oss_verdict.event_facts WHERE event_id=$1")
                .bind(&f.event_id)
                .fetch_one(&self.pool)
                .await
                .map_err(unavailable)?
                .try_get("payload_hash")
                .map_err(unavailable)?;
        if existing == f.payload_hash {
            return Ok(UpsertOutcome::DuplicateIdentical);
        }
        sqlx::query(
            "INSERT INTO oss_verdict.event_fact_conflicts
                 (event_id, existing_payload_hash, conflicting_payload_hash, conflicting_payload)
             VALUES ($1,$2,$3,$4)",
        )
        .bind(&f.event_id)
        .bind(&existing)
        .bind(&f.payload_hash)
        .bind(f.conflict_payload())
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(UpsertOutcome::Quarantined)
    }

    async fn span_count(&self) -> Result<i64, StoreError> {
        sqlx::query("SELECT count(*) AS n FROM oss_verdict.span_facts")
            .fetch_one(&self.pool)
            .await
            .map_err(unavailable)?
            .try_get("n")
            .map_err(unavailable)
    }

    async fn model_call_count(&self) -> Result<i64, StoreError> {
        sqlx::query(
            "SELECT count(DISTINCT idempotency_key) AS n
             FROM oss_verdict.span_facts WHERE is_model_call",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?
        .try_get("n")
        .map_err(unavailable)
    }

    async fn span_conflicts(&self) -> Result<Vec<SpanConflict>, StoreError> {
        let rows = sqlx::query(
            "SELECT trace_id, span_id, existing_payload_hash, conflicting_payload_hash
             FROM oss_verdict.span_fact_conflicts ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        rows.into_iter()
            .map(|r| {
                Ok(SpanConflict {
                    trace_id: r.try_get("trace_id").map_err(unavailable)?,
                    span_id: r.try_get("span_id").map_err(unavailable)?,
                    existing_payload_hash: r
                        .try_get("existing_payload_hash")
                        .map_err(unavailable)?,
                    conflicting_payload_hash: r
                        .try_get("conflicting_payload_hash")
                        .map_err(unavailable)?,
                })
            })
            .collect()
    }

    async fn get_checkpoint(&self, source: &str) -> Result<Checkpoint, StoreError> {
        let row = sqlx::query(
            "SELECT watermark_unix_nano, overlap_nanos, spans_seen, events_seen, conflicts_seen
             FROM oss_verdict.ingest_checkpoints WHERE source=$1",
        )
        .bind(source)
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?;
        let Some(r) = row else {
            return Ok(Checkpoint::default());
        };
        Ok(Checkpoint {
            watermark_unix_nano: r.try_get("watermark_unix_nano").map_err(unavailable)?,
            overlap_nanos: r.try_get("overlap_nanos").map_err(unavailable)?,
            spans_seen: r.try_get("spans_seen").map_err(unavailable)?,
            events_seen: r.try_get("events_seen").map_err(unavailable)?,
            conflicts_seen: r.try_get("conflicts_seen").map_err(unavailable)?,
        })
    }

    async fn set_checkpoint(&self, source: &str, cp: &Checkpoint) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO oss_verdict.ingest_checkpoints
                 (source, watermark_unix_nano, overlap_nanos, spans_seen, events_seen,
                  conflicts_seen, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6, now())
             ON CONFLICT (source) DO UPDATE SET
                 watermark_unix_nano = EXCLUDED.watermark_unix_nano,
                 overlap_nanos       = EXCLUDED.overlap_nanos,
                 spans_seen          = EXCLUDED.spans_seen,
                 events_seen         = EXCLUDED.events_seen,
                 conflicts_seen      = EXCLUDED.conflicts_seen,
                 updated_at          = now()",
        )
        .bind(source)
        .bind(cp.watermark_unix_nano)
        .bind(cp.overlap_nanos)
        .bind(cp.spans_seen)
        .bind(cp.events_seen)
        .bind(cp.conflicts_seen)
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(())
    }
}
