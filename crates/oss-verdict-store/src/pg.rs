//! sqlx Postgres implementation (skeleton). Uses runtime queries so the
//! crate builds without a live database.

use crate::canon::{EventFact, SpanFact};
use crate::fact::{
    Checkpoint, EventConflict, FactStore, SpanConflict, ThreadSummary, TraceCheck, TraceCorrection,
    UpsertOutcome,
};
use crate::{
    next_revision, AttemptTally, AttemptWork, ContractKey, DecisionFilter, EvidenceFilter,
    IdemClaim, NewArtifact, NewAttempt, NewContract, NewEvidence, NewOutcome, NewRun, NewVerdict,
    ObservedAccept, ObservedAccepts, OutcomeLabel, OutcomeSource, Redo, Store, StoreError,
    StoredArtifact, StoredAttempt, StoredContract, StoredEvidence, StoredOutcome, StoredRun,
    StoredVerdict, TraceAccept, VerdictObligationRow, ACCEPT,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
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

/// A row that does not decode is a service fault, not an outage.
fn decode(e: sqlx::Error) -> StoreError {
    StoreError::Internal(e.to_string())
}

/// Classify a failed read by SQLSTATE, as [`write_err`] does: a connection,
/// resource or contention error is `Unavailable`, while a missing table or
/// privilege is `Internal`, since retrying meets it again.
fn read_err(e: sqlx::Error) -> StoreError {
    match write_err(e) {
        StoreError::Conflict(m) | StoreError::Refused(m) => StoreError::Internal(m),
        other => other,
    }
}

/// Classify a failed write by SQLSTATE:
/// - an integrity violation (class 23) is the caller's `Conflict`;
/// - a value Postgres cannot hold (class 22, data exception) or a row over
///   its limits (class 54) is `Refused`: the same data fails again;
/// - connection, resource and contention errors, timeouts and a server that
///   is read-only (as during a failover) are a retryable `Unavailable`;
/// - anything else is `Internal`.
fn write_err(e: sqlx::Error) -> StoreError {
    let Some(db) = e.as_database_error() else {
        return StoreError::Unavailable(e.to_string());
    };
    let code = db.code().unwrap_or_default();
    let msg = db.message().to_string();
    match &code[..code.len().min(2)] {
        "23" => StoreError::Conflict(msg),
        "22" | "54" => StoreError::Refused(format!("{code}: {msg}")),
        "08" | "53" | "57" => StoreError::Unavailable(msg),
        _ if matches!(&*code, "25006" | "40001" | "40P01" | "55P03") => {
            StoreError::Unavailable(msg)
        }
        _ => StoreError::Internal(format!("{code}: {msg}")),
    }
}

fn contract_from_row(r: &sqlx::postgres::PgRow) -> Result<StoredContract, StoreError> {
    Ok(StoredContract {
        id: r.try_get("id").map_err(decode)?,
        contract: NewContract {
            key: ContractKey {
                tenant: r.try_get("tenant_id").map_err(decode)?,
                project: r.try_get("project_id").map_err(decode)?,
                thread: r.try_get("thread_id").map_err(decode)?,
                version: r.try_get::<i32, _>("version").map_err(decode)? as u32,
            },
            digest: r.try_get("digest").map_err(decode)?,
            author_model: r.try_get("author_model").map_err(decode)?,
            checks: r.try_get("checks").map_err(decode)?,
            decision_refs: r.try_get("decision_refs").map_err(decode)?,
            content_hashes: r.try_get("content_hashes").map_err(decode)?,
        },
        obligations: r.try_get("obligations").map_err(decode)?,
        frozen_at: r.try_get("frozen_at").map_err(decode)?,
    })
}

fn work_from_row(r: &sqlx::postgres::PgRow) -> Result<AttemptWork, StoreError> {
    Ok(AttemptWork {
        kind: r.try_get("kind").map_err(decode)?,
        cost_usd: r.try_get("cost_usd").map_err(decode)?,
        duration_secs: r.try_get("duration_secs").map_err(decode)?,
    })
}

fn attempt_from_row(r: &sqlx::postgres::PgRow) -> Result<StoredAttempt, StoreError> {
    Ok(StoredAttempt {
        attempt: NewAttempt {
            id: r.try_get("id").map_err(decode)?,
            thread_id: r.try_get("thread_id").map_err(decode)?,
            contract_id: r.try_get("contract_id").map_err(decode)?,
            tenant_id: r.try_get("tenant_id").map_err(decode)?,
            project_id: r.try_get("project_id").map_err(decode)?,
            principal_issuer: r.try_get("principal_issuer").map_err(decode)?,
            principal_subject: r.try_get("principal_subject").map_err(decode)?,
            model_provider: r.try_get("model_provider").map_err(decode)?,
            model_version: r.try_get("model_version").map_err(decode)?,
            generation_settings: r.try_get("generation_settings").map_err(decode)?,
            toolset_version: r.try_get("toolset_version").map_err(decode)?,
            shim_policy_version: r.try_get("shim_policy_version").map_err(decode)?,
            active_shims: r.try_get("active_shims").map_err(decode)?,
            environment_id: r.try_get("environment_id").map_err(decode)?,
            input_artifact_digest: r.try_get("input_artifact_digest").map_err(decode)?,
            budget: r.try_get("budget").map_err(decode)?,
        },
        work: work_from_row(r)?,
        started_at: r.try_get("started_at").map_err(decode)?,
    })
}

fn evidence_from_row(r: &sqlx::postgres::PgRow) -> Result<StoredEvidence, StoreError> {
    Ok(StoredEvidence {
        id: r.try_get("id").map_err(decode)?,
        evidence: NewEvidence {
            contract_id: r.try_get("contract_id").map_err(decode)?,
            obligation_id: r.try_get("obligation_id").map_err(decode)?,
            attempt_id: r.try_get("attempt_id").map_err(decode)?,
            artifact_digest: r.try_get("artifact_digest").map_err(decode)?,
            environment_id: r.try_get("environment_id").map_err(decode)?,
            procedure_id: r.try_get("procedure_id").map_err(decode)?,
            procedure_version: r.try_get("procedure_version").map_err(decode)?,
            producer_identity: r.try_get("producer_identity").map_err(decode)?,
            tenant_id: r.try_get("tenant_id").map_err(decode)?,
            principal_issuer: r.try_get("principal_issuer").map_err(decode)?,
            principal_subject: r.try_get("principal_subject").map_err(decode)?,
            check_run_id: r.try_get("check_run_id").map_err(decode)?,
            observation: r.try_get("observation").map_err(decode)?,
            limitations: r.try_get("limitations").map_err(decode)?,
            collection_status: r.try_get("collection_status").map_err(decode)?,
            artifact_match: r.try_get("artifact_match").map_err(decode)?,
        },
        collected_at: r.try_get("collected_at").map_err(decode)?,
    })
}

async fn insert_evidence_row<'c>(
    ex: impl sqlx::PgExecutor<'c>,
    e: &NewEvidence,
) -> Result<StoredEvidence, StoreError> {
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
    .fetch_one(ex)
    .await
    .map_err(write_err)?;
    evidence_from_row(&row)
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

async fn insert_attempt_row<'c>(
    ex: impl sqlx::PgExecutor<'c>,
    a: &NewAttempt,
    w: &AttemptWork,
) -> Result<StoredAttempt, StoreError> {
    w.validate().map_err(|m| StoreError::Refused(m.into()))?;
    let row = sqlx::query(
        "INSERT INTO oss_verdict.attempts
             (id, thread_id, contract_id, tenant_id, project_id, principal_issuer,
              principal_subject, model_provider, model_version, generation_settings,
              toolset_version, shim_policy_version, active_shims, environment_id,
              input_artifact_digest, budget, kind, cost_usd, duration_secs)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19)
         RETURNING id, thread_id, contract_id, tenant_id, project_id, principal_issuer,
                   principal_subject, model_provider, model_version, generation_settings,
                   toolset_version, shim_policy_version, active_shims, environment_id,
                   input_artifact_digest, budget, kind, cost_usd, duration_secs, started_at",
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
    .bind(&w.kind)
    .bind(w.cost_usd)
    .bind(w.duration_secs)
    .fetch_one(ex)
    .await
    .map_err(write_err)?;
    attempt_from_row(&row)
}

/// Register an artifact unless its organization already has; the first
/// descriptor is kept.
async fn register_artifact<'c>(
    ex: impl sqlx::PgExecutor<'c>,
    a: &NewArtifact,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO oss_verdict.artifacts
             (artifact_digest, kind, ref, thread_id, tenant_id, principal_issuer, principal_subject)
         VALUES ($1,$2,$3,$4,$5,$6,$7)
         ON CONFLICT (tenant_id, artifact_digest) DO NOTHING",
    )
    .bind(&a.artifact_digest)
    .bind(&a.kind)
    .bind(&a.reference)
    .bind(&a.thread_id)
    .bind(&a.tenant_id)
    .bind(&a.principal_issuer)
    .bind(&a.principal_subject)
    .execute(ex)
    .await
    .map_err(write_err)?;
    Ok(())
}

/// Insert a verdict and its per-obligation rows, in the caller's transaction,
/// as `revision`: the first, or the one `redo` asks for. `attempt_id` is the
/// attempt of the run that issued it, if a run did.
async fn insert_verdict_rows(
    tx: &mut sqlx::PgConnection,
    v: NewVerdict,
    revision: i32,
    redo: Option<Redo>,
    attempt_id: Option<&str>,
) -> Result<StoredVerdict, StoreError> {
    let (revises, redo_reason) = match redo {
        Some(redo) => (Some(redo.revises), Some(redo.reason)),
        None => (None, None),
    };
    let header = sqlx::query(
        "INSERT INTO oss_verdict.verdicts
             (contract_id, contract_version, artifact_digest, environment_id,
              evaluator_version, decision, accepted_scope, limitations, next_action,
              runner_id, tenant_id, principal_issuer, principal_subject,
              revision, revises, redo_reason, attempt_id)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)
         RETURNING id, issued_at",
    )
    .bind(v.contract_id)
    .bind(v.contract_version)
    .bind(&v.artifact_digest)
    .bind(&v.environment_id)
    .bind(&v.evaluator_version)
    .bind(&v.decision)
    .bind(&v.accepted_scope)
    .bind(&v.limitations)
    .bind(&v.next_action)
    .bind(&v.runner_id)
    .bind(&v.tenant_id)
    .bind(&v.principal_issuer)
    .bind(&v.principal_subject)
    .bind(revision)
    .bind(revises)
    .bind(&redo_reason)
    .bind(attempt_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(write_err)?;
    let id: i64 = header.try_get("id").map_err(decode)?;
    let issued_at: chrono::DateTime<chrono::Utc> = header.try_get("issued_at").map_err(decode)?;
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
    Ok(StoredVerdict {
        id,
        verdict: v,
        issued_at,
        revision,
        revises,
        redo_reason,
    })
}

/// The newest verdict for `v`'s contract, artifact, environment and
/// evaluator, as `(id, revision)`, read in the caller's transaction.
async fn newest_revision(
    tx: &mut sqlx::PgConnection,
    v: &NewVerdict,
) -> Result<Option<(i64, i32)>, sqlx::Error> {
    let newest = sqlx::query(
        "SELECT id, revision FROM oss_verdict.verdicts
         WHERE contract_id=$1 AND contract_version=$2 AND artifact_digest=$3
           AND evaluator_version=$4 AND environment_id=$5
         ORDER BY revision DESC LIMIT 1",
    )
    .bind(v.contract_id)
    .bind(v.contract_version)
    .bind(&v.artifact_digest)
    .bind(&v.evaluator_version)
    .bind(&v.environment_id)
    .fetch_optional(&mut *tx)
    .await?;
    newest
        .map(|r| Ok((r.try_get("id")?, r.try_get("revision")?)))
        .transpose()
}

/// Insert a run's records, in the caller's transaction, its verdict as
/// `revision`.
async fn insert_run(
    tx: &mut sqlx::PgConnection,
    mut run: NewRun,
    revision: i32,
) -> Result<StoredRun, StoreError> {
    let redo = run.redo.take();
    let attempt = insert_attempt_row(&mut *tx, &run.attempt, &run.work).await?;
    register_artifact(&mut *tx, &run.artifact).await?;
    let mut evidence = Vec::with_capacity(run.evidence.len());
    for e in &run.evidence {
        evidence.push(insert_evidence_row(&mut *tx, e).await?);
    }
    let ids: Vec<i64> = evidence.iter().map(|e| e.id).collect();
    let verdict = insert_verdict_rows(
        tx,
        run.verdict_citing(&ids)?,
        revision,
        redo,
        Some(&run.attempt.id),
    )
    .await?;
    Ok(StoredRun {
        attempt,
        evidence,
        verdict,
    })
}

const VERDICT_COLUMNS: &str = "v.id, v.contract_id, v.contract_version, v.artifact_digest, \
     v.environment_id, v.evaluator_version, v.decision, v.accepted_scope, v.limitations, \
     v.next_action, v.runner_id, v.tenant_id, v.principal_issuer, v.principal_subject, v.issued_at, \
     v.revision, v.revises, v.redo_reason";

/// Whether verdict `v` is the one that counts: no later revision exists for
/// its contract, artifact, environment and evaluator.
const NEWEST_REVISION: &str = "NOT EXISTS (
         SELECT 1 FROM oss_verdict.verdicts later
         WHERE later.contract_id = v.contract_id
           AND later.contract_version = v.contract_version
           AND later.artifact_digest = v.artifact_digest
           AND later.evaluator_version = v.evaluator_version
           AND later.environment_id = v.environment_id
           AND later.revision > v.revision)";

impl PgStore {
    /// Verdicts from header rows selected with `VERDICT_COLUMNS`, in the same
    /// order, each with its per-obligation rows (loaded in one query).
    async fn verdicts_from_rows(
        &self,
        rows: Vec<sqlx::postgres::PgRow>,
    ) -> Result<Vec<StoredVerdict>, StoreError> {
        if rows.is_empty() {
            return Ok(vec![]);
        }
        let ids = rows
            .iter()
            .map(|h| h.try_get::<i64, _>("id").map_err(decode))
            .collect::<Result<Vec<_>, _>>()?;
        let mut by_verdict: std::collections::HashMap<i64, Vec<VerdictObligationRow>> =
            std::collections::HashMap::new();
        for r in sqlx::query(
            "SELECT verdict_id, obligation_id, state, evidence_ids, reason
             FROM oss_verdict.verdict_obligations WHERE verdict_id = ANY($1) ORDER BY id",
        )
        .bind(&ids)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?
        {
            by_verdict
                .entry(r.try_get("verdict_id").map_err(decode)?)
                .or_default()
                .push(VerdictObligationRow {
                    obligation_id: r.try_get("obligation_id").map_err(decode)?,
                    state: r.try_get("state").map_err(decode)?,
                    evidence_ids: r.try_get("evidence_ids").map_err(decode)?,
                    reason: r.try_get("reason").map_err(decode)?,
                });
        }
        rows.iter()
            .zip(ids)
            .map(|(h, id)| {
                Ok(StoredVerdict {
                    id,
                    verdict: NewVerdict {
                        contract_id: h.try_get("contract_id").map_err(decode)?,
                        contract_version: h.try_get("contract_version").map_err(decode)?,
                        artifact_digest: h.try_get("artifact_digest").map_err(decode)?,
                        // Verdicts issued before migration 0010 have none.
                        environment_id: h
                            .try_get::<Option<String>, _>("environment_id")
                            .map_err(decode)?
                            .unwrap_or_default(),
                        evaluator_version: h.try_get("evaluator_version").map_err(decode)?,
                        decision: h.try_get("decision").map_err(decode)?,
                        accepted_scope: h.try_get("accepted_scope").map_err(decode)?,
                        limitations: h.try_get("limitations").map_err(decode)?,
                        next_action: h.try_get("next_action").map_err(decode)?,
                        runner_id: h.try_get("runner_id").map_err(decode)?,
                        tenant_id: h.try_get("tenant_id").map_err(decode)?,
                        principal_issuer: h.try_get("principal_issuer").map_err(decode)?,
                        principal_subject: h.try_get("principal_subject").map_err(decode)?,
                        obligations: by_verdict.remove(&id).unwrap_or_default(),
                    },
                    issued_at: h.try_get("issued_at").map_err(decode)?,
                    revision: h.try_get("revision").map_err(decode)?,
                    revises: h.try_get("revises").map_err(decode)?,
                    redo_reason: h.try_get("redo_reason").map_err(decode)?,
                })
            })
            .collect()
    }
}

async fn write_outcome<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Postgres>,
    o: NewOutcome,
) -> Result<StoredOutcome, StoreError> {
    let r = sqlx::query(
        "INSERT INTO oss_verdict.outcomes
                 (tenant_id, verdict_id, label, source, cites, note, trace_event_id,
                  principal_issuer, principal_subject)
             SELECT $1::text, $2::bigint, $3::text, $4::text, $5::text, $6::text, $7::text,
                    $8::text, $9::text
             WHERE EXISTS (SELECT 1 FROM oss_verdict.verdicts
                           WHERE tenant_id = $1 AND id = $2 AND decision = $10)
             ON CONFLICT (trace_event_id) DO NOTHING
             RETURNING id, recorded_at",
    )
    .bind(&o.tenant_id)
    .bind(o.verdict_id)
    .bind(o.label.as_str())
    .bind(o.source.as_str())
    .bind(&o.cites)
    .bind(&o.note)
    .bind(&o.trace_event_id)
    .bind(&o.principal_issuer)
    .bind(&o.principal_subject)
    .bind(ACCEPT)
    .fetch_optional(executor)
    .await
    .map_err(write_err)?
    .ok_or_else(|| {
        StoreError::Conflict(
            "outcome references no accepted verdict in its organization, \
                 or its trace event is already recorded"
                .into(),
        )
    })?;
    Ok(StoredOutcome {
        id: r.try_get("id").map_err(decode)?,
        recorded_at: r.try_get("recorded_at").map_err(decode)?,
        outcome: o,
    })
}

async fn read_outcomes<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Postgres>,
    tenant_id: &str,
    verdict_id: i64,
) -> Result<Vec<StoredOutcome>, StoreError> {
    sqlx::query(
        "SELECT id, tenant_id, verdict_id, label, source, cites, note, trace_event_id,
                    principal_issuer, principal_subject, recorded_at
             FROM oss_verdict.outcomes WHERE tenant_id = $1 AND verdict_id = $2 ORDER BY id",
    )
    .bind(tenant_id)
    .bind(verdict_id)
    .fetch_all(executor)
    .await
    .map_err(unavailable)?
    .iter()
    .map(|r| {
        Ok(StoredOutcome {
            id: r.try_get("id").map_err(decode)?,
            outcome: NewOutcome {
                tenant_id: r.try_get("tenant_id").map_err(decode)?,
                verdict_id: r.try_get("verdict_id").map_err(decode)?,
                label: OutcomeLabel::parse(r.try_get("label").map_err(decode)?)?,
                source: OutcomeSource::parse(r.try_get("source").map_err(decode)?)?,
                cites: r.try_get("cites").map_err(decode)?,
                note: r.try_get("note").map_err(decode)?,
                trace_event_id: r.try_get("trace_event_id").map_err(decode)?,
                principal_issuer: r.try_get("principal_issuer").map_err(decode)?,
                principal_subject: r.try_get("principal_subject").map_err(decode)?,
            },
            recorded_at: r.try_get("recorded_at").map_err(decode)?,
        })
    })
    .collect()
}

#[async_trait]
impl Store for PgStore {
    async fn change_verdicts(&self, b: &crate::ChangeVerdict) -> Result<Vec<i64>, StoreError> {
        sqlx::query_scalar("SELECT v.id FROM oss_verdict.verdicts v JOIN oss_verdict.attempts a ON a.tenant_id=v.tenant_id AND a.id=v.attempt_id WHERE v.tenant_id=$1 AND a.generation_settings->'_oss_verdict_change'->>'project'=$2 AND a.generation_settings->'_oss_verdict_change'->>'thread'=$3 AND a.generation_settings->'_oss_verdict_change'->>'repository'=$4 AND a.generation_settings->'_oss_verdict_change'->>'head'=$5 ORDER BY v.id")
          .bind(&b.tenant_id).bind(&b.project_id).bind(&b.thread_id).bind(&b.repository_id).bind(&b.head_sha)
          .fetch_all(&self.pool).await.map_err(read_err)
    }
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

    async fn insert_attempt_with(
        &self,
        a: NewAttempt,
        work: AttemptWork,
    ) -> Result<StoredAttempt, StoreError> {
        insert_attempt_row(&self.pool, &a, &work).await
    }

    async fn attempt_tallies(
        &self,
        tenant_id: &str,
        since: DateTime<Utc>,
    ) -> Result<Vec<AttemptTally>, StoreError> {
        sqlx::query(
            "SELECT a.model_version, a.toolset_version, a.kind, a.cost_usd, a.duration_secs,
                    v.decision,
                    EXISTS (SELECT 1 FROM oss_verdict.outcomes o
                            WHERE o.tenant_id = a.tenant_id AND o.verdict_id = v.id
                              AND o.label = 'boomerang') AS boomerang
             FROM oss_verdict.attempts a
             LEFT JOIN oss_verdict.verdicts v
                    ON v.tenant_id = a.tenant_id AND v.attempt_id = a.id
             WHERE a.tenant_id = $1 AND a.started_at >= $2",
        )
        .bind(tenant_id)
        .bind(since)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?
        .iter()
        .map(|r| {
            Ok(AttemptTally {
                model: r.try_get("model_version").map_err(decode)?,
                harness: r.try_get("toolset_version").map_err(decode)?,
                work: work_from_row(r)?,
                decision: r.try_get("decision").map_err(decode)?,
                boomerang: r.try_get("boomerang").map_err(decode)?,
            })
        })
        .collect()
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
                    input_artifact_digest, budget, kind, cost_usd, duration_secs, started_at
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
        .try_get("recorded_at").map_err(decode)?;
        Ok(StoredArtifact {
            artifact: a,
            recorded_at,
        })
    }

    async fn insert_evidence(&self, e: NewEvidence) -> Result<StoredEvidence, StoreError> {
        insert_evidence_row(&self.pool, &e).await
    }

    async fn attach_evidence(
        &self,
        a: NewArtifact,
        e: NewEvidence,
    ) -> Result<StoredEvidence, StoreError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        register_artifact(&mut *tx, &a).await?;
        let stored = insert_evidence_row(&mut *tx, &e).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(stored)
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

    async fn latest_evidence_per_procedure(
        &self,
        tenant_id: &str,
        contract_id: i64,
        environment_id: Option<&str>,
    ) -> Result<Vec<StoredEvidence>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, contract_id, obligation_id, attempt_id, artifact_digest, environment_id,
                    procedure_id, procedure_version, producer_identity, tenant_id,
                    principal_issuer, principal_subject, check_run_id, observation, limitations,
                    collection_status, artifact_match, collected_at
             FROM oss_verdict.evidence
             WHERE id IN (SELECT MAX(id) FROM oss_verdict.evidence
                          WHERE tenant_id=$1 AND contract_id=$2 AND procedure_id IS NOT NULL
                            AND ($3::text IS NULL OR environment_id=$3)
                          GROUP BY procedure_id)
             ORDER BY id",
        )
        .bind(tenant_id)
        .bind(contract_id)
        .bind(environment_id)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        rows.iter().map(evidence_from_row).collect()
    }

    async fn record_run(&self, run: NewRun) -> Result<StoredRun, StoreError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        // Serialize a redo with repair declarations on this revision.
        if let Some(redo) = &run.redo {
            sqlx::query(
                "SELECT id FROM oss_verdict.verdicts WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
            )
            .bind(&run.verdict.tenant_id)
            .bind(redo.revises)
            .fetch_optional(&mut *tx)
            .await
            .map_err(unavailable)?;
        }
        // Two runs can both find no verdict here, or both find the verdict
        // they redo to be the newest. The verdict's unique key, which
        // includes the revision, then lets only one commit: the other waits
        // for it at its own verdict insert, is refused there and rolls back
        // whole.
        let revision = newest_revision(&mut tx, &run.verdict)
            .await
            .map_err(read_err)
            .and_then(|newest| next_revision(newest, run.redo.as_ref()));
        let stored = match revision {
            Ok(revision) => insert_run(&mut tx, run, revision).await,
            Err(refused) => Err(refused),
        };
        // A refused run is taken back now, not when the connection is next
        // used, so it holds nothing another writer waits for.
        match stored {
            Ok(stored) => {
                tx.commit().await.map_err(unavailable)?;
                Ok(stored)
            }
            Err(refused) => {
                let _ = tx.rollback().await;
                Err(refused)
            }
        }
    }

    async fn insert_verdict(&self, v: NewVerdict) -> Result<StoredVerdict, StoreError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let stored = insert_verdict_rows(&mut tx, v, 1, None, None).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(stored)
    }

    async fn get_verdict(
        &self,
        key: &ContractKey,
        artifact_digest: &str,
        environment_id: &str,
        evaluator_version: &str,
    ) -> Result<Option<StoredVerdict>, StoreError> {
        let rows = sqlx::query(&format!(
            "SELECT {VERDICT_COLUMNS}
             FROM oss_verdict.verdicts v
             JOIN oss_verdict.eval_contracts c ON c.id = v.contract_id
             WHERE c.tenant_id=$1 AND c.project_id=$2 AND c.thread_id=$3 AND c.version=$4
               AND v.artifact_digest=$5 AND v.environment_id=$6 AND v.evaluator_version=$7
             ORDER BY v.revision DESC LIMIT 1"
        ))
        .bind(&key.tenant)
        .bind(&key.project)
        .bind(&key.thread)
        .bind(key.version as i32)
        .bind(artifact_digest)
        .bind(environment_id)
        .bind(evaluator_version)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(self.verdicts_from_rows(rows).await?.pop())
    }

    async fn verdicts_for_decision(
        &self,
        f: &DecisionFilter,
    ) -> Result<Vec<StoredVerdict>, StoreError> {
        let rows = sqlx::query(&format!(
            "SELECT {VERDICT_COLUMNS}
             FROM oss_verdict.verdicts v
             JOIN oss_verdict.eval_contracts c
               ON c.tenant_id = v.tenant_id AND c.id = v.contract_id
             WHERE v.tenant_id = $1 AND ($3::bigint IS NULL OR v.id < $3)
               AND EXISTS (SELECT 1 FROM jsonb_array_elements(c.obligations) o
                           WHERE jsonb_typeof(o -> 'decision_ref') = 'string'
                             AND o ->> 'decision_ref' = $2
                             AND jsonb_typeof(o -> 'id') = 'string')
             ORDER BY v.id DESC LIMIT $4"
        ))
        .bind(&f.tenant_id)
        .bind(&f.decision_ref)
        .bind(f.before)
        .bind(i64::from(f.limit))
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        self.verdicts_from_rows(rows).await
    }

    async fn get_verdict_by_id(
        &self,
        tenant_id: &str,
        id: i64,
    ) -> Result<Option<StoredVerdict>, StoreError> {
        let rows = sqlx::query(&format!(
            "SELECT {VERDICT_COLUMNS} FROM oss_verdict.verdicts v
             WHERE v.tenant_id = $1 AND v.id = $2"
        ))
        .bind(tenant_id)
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(self.verdicts_from_rows(rows).await?.pop())
    }

    async fn insert_outcome(&self, o: NewOutcome) -> Result<StoredOutcome, StoreError> {
        write_outcome(&self.pool, o).await
    }

    async fn outcomes_for_verdict(
        &self,
        tenant_id: &str,
        verdict_id: i64,
    ) -> Result<Vec<StoredOutcome>, StoreError> {
        read_outcomes(&self.pool, tenant_id, verdict_id).await
    }

    async fn declare_repair(
        &self,
        mut o: NewOutcome,
        correction: i64,
    ) -> Result<StoredOutcome, StoreError> {
        crate::prepare_repair(&mut o, correction)?;
        let mut tx = self.pool.begin().await.map_err(unavailable)?;

        // Lock both immutable parents in ID order. Redo locks the same row
        // before creating a successor. Check freshness in the next statement
        // so a redo committed while we waited is visible at READ COMMITTED.
        sqlx::query("SELECT id FROM oss_verdict.verdicts WHERE tenant_id=$1 AND id IN ($2,$3) ORDER BY id FOR UPDATE")
            .bind(&o.tenant_id).bind(o.verdict_id).bind(correction)
            .fetch_all(&mut *tx).await.map_err(unavailable)?;

        let (eligible, current): (bool, bool) = sqlx::query_as(&format!(
            "SELECT count(*) = 2 AND count(DISTINCT v.artifact_digest) = 2
                    AND count(DISTINCT c.project_id) = 1,
                    count(CASE WHEN {NEWEST_REVISION} THEN 1 END) = 2
             FROM oss_verdict.verdicts v JOIN oss_verdict.eval_contracts c ON c.id = v.contract_id
             WHERE v.tenant_id = $1 AND v.id IN ($2,$3) AND v.decision='accept'"
        ))
        .bind(&o.tenant_id)
        .bind(o.verdict_id)
        .bind(correction)
        .fetch_one(&mut *tx)
        .await
        .map_err(unavailable)?;
        if !eligible {
            return Err(StoreError::Conflict(crate::INVALID_REPAIR.into()));
        }
        let existing = read_outcomes(&mut *tx, &o.tenant_id, o.verdict_id)
            .await?
            .into_iter()
            .find(|row| row.outcome.same_repair(&o));
        let stored = match existing {
            Some(row) => row.replay_repair(&o)?,
            None if current => write_outcome(&mut *tx, o).await?,
            None => return Err(StoreError::Conflict(crate::INVALID_REPAIR.into())),
        };
        tx.commit().await.map_err(unavailable)?;
        Ok(stored)
    }

    async fn correction_history(
        &self,
        tenant: &str,
    ) -> Result<crate::CorrectionHistory, StoreError> {
        let (reports, corrected_acceptances, manual, trace): (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT count(*), count(DISTINCT verdict_id),
                    count(CASE WHEN source='manual' THEN 1 END),
                    count(CASE WHEN source='trace' THEN 1 END)
             FROM oss_verdict.outcomes WHERE tenant_id=$1 AND label='boomerang'",
        )
        .bind(tenant)
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(crate::CorrectionHistory {
            reports,
            corrected_acceptances,
            manual,
            trace,
        })
    }

    async fn observed_accepts(
        &self,
        tenant_id: &str,
        observed_before: chrono::DateTime<chrono::Utc>,
        limit: u32,
    ) -> Result<ObservedAccepts, StoreError> {
        // One piece of work per (contract, files): its first accept, and the
        // first of its accepts that came back, among the verdicts that
        // count.
        let work = format!(
            "WITH follow_up AS (
                 SELECT verdict_id,
                        min(CASE WHEN label = 'boomerang' THEN recorded_at END) AS corrected_at,
                        max(CASE WHEN label = 'clean' THEN recorded_at END) AS clean_at
                 FROM oss_verdict.outcomes WHERE tenant_id = $1 GROUP BY verdict_id),
             work AS (
                 SELECT min(v.issued_at) AS first_at, min(v.id) AS first_id,
                        min(CASE WHEN f.corrected_at IS NOT NULL THEN v.id END) AS boomerang_id,
                        min(f.corrected_at) AS corrected_at, max(f.clean_at) AS clean_at
                 FROM oss_verdict.verdicts v LEFT JOIN follow_up f ON f.verdict_id = v.id
                 WHERE v.tenant_id = $1 AND v.decision = $2 AND {NEWEST_REVISION}
                 GROUP BY v.contract_id, v.artifact_digest)"
        );
        // One snapshot. Rank the two age groups independently so recent
        // work cannot displace older items from the windowed sample.
        // Count pending items before applying the row limit.
        let rows = sqlx::query(&format!(
            "{work}, ranked AS (
                 SELECT *,
                     row_number() OVER (PARTITION BY (first_at > $3)
                                        ORDER BY first_at DESC, first_id DESC) AS position_in_group,
                     count(CASE WHEN first_at > $3 THEN 1 END) OVER () AS pending,
                     count(CASE WHEN first_at > $3 THEN boomerang_id END) OVER () AS came_back
                 FROM work)
             SELECT * FROM ranked WHERE position_in_group <= $4
             ORDER BY first_at DESC, first_id DESC"
        ))
        .bind(tenant_id)
        .bind(ACCEPT)
        .bind(observed_before)
        .bind(i64::from(limit.max(1)))
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        let mut out = ObservedAccepts::default();
        if let Some(row) = rows.first() {
            out.pending = row.try_get("pending").map_err(decode)?;
            out.came_back = row.try_get("came_back").map_err(decode)?;
        }
        for r in &rows {
            let item = ObservedAccept {
                first_verdict_id: r.try_get("first_id").map_err(decode)?,
                boomerang_verdict_id: r.try_get("boomerang_id").map_err(decode)?,
                first_at: r.try_get("first_at").map_err(decode)?,
                corrected_at: r.try_get("corrected_at").map_err(decode)?,
                clean_at: r.try_get("clean_at").map_err(decode)?,
            };
            if out.latest.len() < limit as usize {
                out.latest.push(item);
            }
            if item.first_at <= observed_before && out.accepts.len() < limit as usize {
                out.accepts.push(item);
            }
        }
        Ok(out)
    }

    async fn accepts_from_trace_thread(
        &self,
        thread: &str,
        at: chrono::DateTime<chrono::Utc>,
        limit: u32,
    ) -> Result<Vec<TraceAccept>, StoreError> {
        // The newest per organization, among the verdicts that count; an
        // attempt on its contract's own thread is not on a trace thread.
        sqlx::query(&format!(
            "SELECT tenant_id, id FROM (
                 SELECT v.tenant_id, v.id, v.issued_at,
                        row_number() OVER (PARTITION BY v.tenant_id
                                           ORDER BY v.issued_at DESC, v.id DESC) AS n
                 FROM oss_verdict.verdicts v
                 WHERE v.decision = $3 AND v.issued_at <= $2 AND {NEWEST_REVISION}
                   AND (v.tenant_id, v.contract_id, v.artifact_digest) IN (
                       SELECT e.tenant_id, e.contract_id, e.artifact_digest
                       FROM oss_verdict.attempts a
                       JOIN oss_verdict.eval_contracts c
                         ON c.tenant_id = a.tenant_id AND c.id = a.contract_id
                       JOIN oss_verdict.evidence e
                         ON e.tenant_id = a.tenant_id AND e.attempt_id = a.id
                        AND e.contract_id = a.contract_id
                       WHERE a.thread_id = $1 AND a.thread_id <> c.thread_id)
             ) newest WHERE n = 1
             ORDER BY issued_at DESC, id DESC LIMIT $4"
        ))
        .bind(thread)
        .bind(at)
        .bind(ACCEPT)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?
        .iter()
        .map(|r| {
            Ok(TraceAccept {
                tenant_id: r.try_get("tenant_id").map_err(decode)?,
                verdict_id: r.try_get("id").map_err(decode)?,
            })
        })
        .collect()
    }

    async fn idem_claim(&self, s: &str, k: &str, h: &str) -> Result<IdemClaim, StoreError> {
        // Claim atomically: a fresh (scope, key) inserts and returns New; an
        // existing one is compared on hash and completion status.
        // A key left in progress past the lease (its request died before
        // completing or releasing) is reclaimed instead of blocking forever.
        let inserted = sqlx::query(
            "INSERT INTO oss_verdict.idempotency_keys (scope, key, request_hash)
             VALUES ($1,$2,$3)
             ON CONFLICT (scope, key) DO UPDATE
                 SET request_hash = EXCLUDED.request_hash, created_at = now()
                 WHERE idempotency_keys.status_code IS NULL
                   AND idempotency_keys.created_at < now() - interval '5 minutes'",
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
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?;
        // Released between the two statements: the other request failed.
        let Some(row) = row else {
            return Ok(IdemClaim::InProgress);
        };
        let hash: String = row.try_get("request_hash").map_err(decode)?;
        let status: Option<i16> = row.try_get("status_code").map_err(decode)?;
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
        let done = sqlx::query(
            "UPDATE oss_verdict.idempotency_keys
             SET status_code=$3, completed_at=now() WHERE scope=$1 AND key=$2",
        )
        .bind(s)
        .bind(k)
        .bind(st as i16)
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;
        match done.rows_affected() {
            1 => Ok(()),
            _ => Err(StoreError::Internal(
                "idempotency key vanished before completion".into(),
            )),
        }
    }

    async fn idem_release(&self, s: &str, k: &str) -> Result<(), StoreError> {
        sqlx::query(
            "DELETE FROM oss_verdict.idempotency_keys
             WHERE scope=$1 AND key=$2 AND status_code IS NULL",
        )
        .bind(s)
        .bind(k)
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(())
    }
}

fn quarantine_outcome(rows_added: u64) -> UpsertOutcome {
    if rows_added == 1 {
        UpsertOutcome::Quarantined
    } else {
        UpsertOutcome::DuplicateIdentical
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
        .map_err(write_err)?;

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
        .map_err(read_err)?
        .try_get("payload_hash")
        .map_err(decode)?;
        if existing == f.payload_hash {
            return Ok(UpsertOutcome::DuplicateIdentical);
        }
        // Record each distinct conflict once, so a rescan does not re-quarantine.
        let added = sqlx::query(
            "INSERT INTO oss_verdict.span_fact_conflicts
                 (trace_id, span_id, existing_payload_hash, conflicting_payload_hash, conflicting_payload)
             SELECT $1,$2,$3,$4,$5
             WHERE NOT EXISTS (SELECT 1 FROM oss_verdict.span_fact_conflicts
                               WHERE trace_id=$1 AND span_id=$2 AND conflicting_payload_hash=$4)",
        )
        .bind(&f.trace_id)
        .bind(&f.span_id)
        .bind(&existing)
        .bind(&f.payload_hash)
        .bind(&f.payload)
        .execute(&self.pool)
        .await
        .map_err(write_err)?;
        Ok(quarantine_outcome(added.rows_affected()))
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
        .map_err(write_err)?;

        if done.rows_affected() == 1 {
            return Ok(UpsertOutcome::Inserted);
        }
        let existing: String =
            sqlx::query("SELECT payload_hash FROM oss_verdict.event_facts WHERE event_id=$1")
                .bind(&f.event_id)
                .fetch_one(&self.pool)
                .await
                .map_err(read_err)?
                .try_get("payload_hash")
                .map_err(decode)?;
        if existing == f.payload_hash {
            return Ok(UpsertOutcome::DuplicateIdentical);
        }
        let added = sqlx::query(
            "INSERT INTO oss_verdict.event_fact_conflicts
                 (event_id, existing_payload_hash, conflicting_payload_hash, conflicting_payload)
             SELECT $1,$2,$3,$4
             WHERE NOT EXISTS (SELECT 1 FROM oss_verdict.event_fact_conflicts
                               WHERE event_id=$1 AND conflicting_payload_hash=$3)",
        )
        .bind(&f.event_id)
        .bind(&existing)
        .bind(&f.payload_hash)
        .bind(&f.payload)
        .execute(&self.pool)
        .await
        .map_err(write_err)?;
        Ok(quarantine_outcome(added.rows_affected()))
    }

    async fn span_count(&self) -> Result<i64, StoreError> {
        sqlx::query("SELECT count(*) AS n FROM oss_verdict.span_facts")
            .fetch_one(&self.pool)
            .await
            .map_err(unavailable)?
            .try_get("n")
            .map_err(decode)
    }

    async fn model_call_count(&self) -> Result<i64, StoreError> {
        sqlx::query(
            "SELECT count(DISTINCT coalesce('key:' || idempotency_key,
                                            'span:' || trace_id || ':' || span_id)) AS n
             FROM oss_verdict.span_facts WHERE is_model_call",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?
        .try_get("n")
        .map_err(decode)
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
                    trace_id: r.try_get("trace_id").map_err(decode)?,
                    span_id: r.try_get("span_id").map_err(decode)?,
                    existing_payload_hash: r.try_get("existing_payload_hash").map_err(decode)?,
                    conflicting_payload_hash: r
                        .try_get("conflicting_payload_hash")
                        .map_err(decode)?,
                })
            })
            .collect()
    }

    async fn event_conflicts(&self) -> Result<Vec<EventConflict>, StoreError> {
        let rows = sqlx::query(
            "SELECT event_id, existing_payload_hash, conflicting_payload_hash
             FROM oss_verdict.event_fact_conflicts ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        rows.into_iter()
            .map(|r| {
                Ok(EventConflict {
                    event_id: r.try_get("event_id").map_err(decode)?,
                    existing_payload_hash: r.try_get("existing_payload_hash").map_err(decode)?,
                    conflicting_payload_hash: r
                        .try_get("conflicting_payload_hash")
                        .map_err(decode)?,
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
        .map_err(read_err)?;
        let Some(r) = row else {
            return Ok(Checkpoint::default());
        };
        Ok(Checkpoint {
            watermark_unix_nano: r.try_get("watermark_unix_nano").map_err(decode)?,
            overlap_nanos: r.try_get("overlap_nanos").map_err(decode)?,
            spans_seen: r.try_get("spans_seen").map_err(decode)?,
            events_seen: r.try_get("events_seen").map_err(decode)?,
            conflicts_seen: r.try_get("conflicts_seen").map_err(decode)?,
        })
    }

    async fn set_checkpoint(&self, source: &str, cp: &Checkpoint) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO oss_verdict.ingest_checkpoints
                 (source, watermark_unix_nano, overlap_nanos, spans_seen, events_seen,
                  conflicts_seen, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6, now())
             ON CONFLICT (source) DO UPDATE SET
                 -- The watermark never moves back, whoever writes it.
                 watermark_unix_nano = GREATEST(oss_verdict.ingest_checkpoints.watermark_unix_nano,
                                                EXCLUDED.watermark_unix_nano),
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
        .map_err(write_err)?;
        Ok(())
    }
    async fn thread_summary(&self, thread_id: &str) -> Result<ThreadSummary, StoreError> {
        let totals = sqlx::query(
            "SELECT count(*) AS spans,
                    min(start_unix_nano) AS first_nano,
                    max(end_unix_nano) AS last_nano
             FROM oss_verdict.span_facts WHERE thread_id = $1",
        )
        .bind(thread_id)
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?;
        // One model call per key. Its usage is the earliest attempt that
        // reported any: a failed first attempt usually reports none.
        let calls = sqlx::query(
            "SELECT count(*) AS calls,
                    coalesce(sum(input_tokens), 0)::BIGINT AS input_tokens,
                    coalesce(sum(output_tokens), 0)::BIGINT AS output_tokens,
                    coalesce(sum(cached_tokens), 0)::BIGINT AS cached_tokens,
                    sum(cost_usd)::DOUBLE PRECISION AS cost_usd
             FROM (
                 SELECT DISTINCT ON (coalesce('key:' || idempotency_key,
                                              'span:' || trace_id || ':' || span_id))
                        input_tokens, output_tokens, cached_tokens, cost_usd
                 FROM oss_verdict.span_facts
                 WHERE thread_id = $1 AND is_model_call
                 ORDER BY coalesce('key:' || idempotency_key,
                                   'span:' || trace_id || ':' || span_id),
                          (input_tokens IS NULL AND output_tokens IS NULL AND cost_usd IS NULL),
                          start_unix_nano, span_id
             ) AS one_per_call",
        )
        .bind(thread_id)
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?;
        let models: Vec<String> = sqlx::query_scalar(
            "SELECT model FROM oss_verdict.span_facts
             WHERE thread_id = $1 AND is_model_call AND model IS NOT NULL
             GROUP BY model ORDER BY model COLLATE \"C\"",
        )
        .bind(thread_id)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        let checks = sqlx::query(
            "SELECT contract_id, check_id, verdict, confidence, start_unix_nano
             FROM oss_verdict.span_facts
             WHERE thread_id = $1 AND check_id IS NOT NULL
             ORDER BY start_unix_nano, span_id",
        )
        .bind(thread_id)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?
        .into_iter()
        .map(|r| {
            Ok(TraceCheck {
                contract_id: r.try_get("contract_id").map_err(decode)?,
                check_id: r.try_get("check_id").map_err(decode)?,
                verdict: r.try_get("verdict").map_err(decode)?,
                confidence: r.try_get("confidence").map_err(decode)?,
                start_unix_nano: r.try_get("start_unix_nano").map_err(decode)?,
            })
        })
        .collect::<Result<_, StoreError>>()?;
        let mut events = std::collections::BTreeMap::new();
        for r in sqlx::query(
            "SELECT event_name, count(*) AS n FROM oss_verdict.event_facts
             WHERE thread_id = $1 GROUP BY event_name",
        )
        .bind(thread_id)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?
        {
            events.insert(
                r.try_get::<String, _>("event_name").map_err(decode)?,
                r.try_get::<i64, _>("n").map_err(decode)?,
            );
        }
        let corrections: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM oss_verdict.event_facts
             WHERE thread_id = $1 AND event_name = $2 AND post_acceptance",
        )
        .bind(thread_id)
        .bind(oss_verdict_schema::attrs::event::CORRECTION)
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(ThreadSummary {
            thread_id: thread_id.to_owned(),
            spans: totals.try_get("spans").map_err(decode)?,
            model_calls: calls.try_get("calls").map_err(decode)?,
            input_tokens: calls.try_get("input_tokens").map_err(decode)?,
            output_tokens: calls.try_get("output_tokens").map_err(decode)?,
            cached_tokens: calls.try_get("cached_tokens").map_err(decode)?,
            cost_usd: calls.try_get("cost_usd").map_err(decode)?,
            models,
            checks,
            events,
            corrections_after_acceptance: corrections,
            first_unix_nano: totals.try_get("first_nano").map_err(decode)?,
            last_unix_nano: totals.try_get("last_nano").map_err(decode)?,
        })
    }

    async fn corrections_after_acceptance(
        &self,
        since: Option<DateTime<Utc>>,
    ) -> Result<Vec<TraceCorrection>, StoreError> {
        // The event name is written into the query, not bound, so Postgres
        // can use the partial index on corrections (migration 0011).
        sqlx::query(&format!(
            "SELECT event_id, thread_id, cites, time_unix_nano AS t, first_seen_at
             FROM oss_verdict.event_facts
             WHERE event_name = '{}' AND post_acceptance
               AND thread_id IS NOT NULL AND time_unix_nano IS NOT NULL
               AND ($1::timestamptz IS NULL OR first_seen_at >= $1)
             ORDER BY first_seen_at, event_id",
            oss_verdict_schema::attrs::event::CORRECTION
        ))
        .bind(since)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?
        .iter()
        .map(|r| {
            Ok(TraceCorrection {
                event_id: r.try_get("event_id").map_err(decode)?,
                thread_id: r.try_get("thread_id").map_err(decode)?,
                cites: r.try_get("cites").map_err(decode)?,
                time_unix_nano: r.try_get("t").map_err(decode)?,
                seen_at: r.try_get("first_seen_at").map_err(decode)?,
            })
        })
        .collect()
    }
}
