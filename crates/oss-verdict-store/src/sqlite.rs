//! SQLite implementation: oss-verdict's records in one local file, with the
//! same keys and rules as Postgres (see `migrations-sqlite/`). JSON values and
//! lists are stored as JSON text; timestamps as RFC 3339 text in microseconds,
//! the precision Postgres keeps.

use crate::{
    next_revision, AttemptTally, AttemptWork, ContractKey, DecisionFilter, EvidenceFilter,
    IdemClaim, NewArtifact, NewAttempt, NewContract, NewEvidence, NewOutcome, NewRun, NewVerdict,
    ObservedAccept, ObservedAccepts, OutcomeLabel, OutcomeSource, Redo, Store, StoreError,
    StoredArtifact, StoredAttempt, StoredContract, StoredEvidence, StoredOutcome, StoredRun,
    StoredVerdict, TraceAccept, VerdictObligationRow, ACCEPT,
};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::de::DeserializeOwned;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteRow,
    SqliteSynchronous,
};
use sqlx::Row;
use std::path::Path;
use std::time::Duration;

/// Embedded numbered migrations (`migrations-sqlite/NNNN_*.sql`).
pub static SQLITE_MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations-sqlite");

/// How long a write waits for another writer before giving up.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct SqliteStore {
    pool: SqlitePool,
}

impl SqliteStore {
    /// Open (creating if missing) the database file at `path`. Writes are
    /// durable when they return, and concurrent writers wait their turn.
    pub async fn open(path: &Path) -> Result<Self, sqlx::Error> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT);
        // Turning on WAL for a new file can report "busy" at once, without
        // waiting, while another process does the same; that passes.
        let started = std::time::Instant::now();
        loop {
            match SqlitePoolOptions::new()
                .max_connections(4)
                .acquire_timeout(BUSY_TIMEOUT)
                .connect_with(options.clone())
                .await
            {
                Ok(pool) => return Ok(Self { pool }),
                Err(e) if is_busy(&e) && started.elapsed() < BUSY_TIMEOUT => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub fn from_pool(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Apply pending migrations. Two processes opening a new file at once can
    /// race to apply the same migration; the loser retries and finds it
    /// applied.
    pub async fn migrate(&self) -> Result<(), sqlx::migrate::MigrateError> {
        let mut attempt = 0;
        loop {
            match SQLITE_MIGRATOR.run(&self.pool).await {
                Ok(()) => return Ok(()),
                // A version this binary does not know will not go away.
                Err(e @ sqlx::migrate::MigrateError::VersionMissing(_)) => return Err(e),
                Err(e) if attempt == 2 => return Err(e),
                Err(_) => attempt += 1,
            }
            tokio::time::sleep(Duration::from_millis(50 * attempt)).await;
        }
    }
}

/// SQLITE_BUSY or SQLITE_LOCKED, with any extended code.
fn is_busy(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .and_then(|db| db.code())
        .and_then(|c| c.parse::<i64>().ok())
        .is_some_and(|c| matches!(c & 0xff, 5 | 6))
}

fn unavailable(e: sqlx::Error) -> StoreError {
    StoreError::Unavailable(e.to_string())
}

fn decode(e: impl std::fmt::Display) -> StoreError {
    StoreError::Internal(e.to_string())
}

/// Classify a failed write: a constraint (including the insert-only triggers)
/// is the caller's `Conflict`; a busy or locked database is a retryable
/// `Unavailable`; anything else is `Internal`.
fn write_err(e: sqlx::Error) -> StoreError {
    let Some(db) = e.as_database_error() else {
        return StoreError::Unavailable(e.to_string());
    };
    let msg = db.message().to_string();
    let code: i64 = db.code().and_then(|c| c.parse().ok()).unwrap_or(0);
    match code & 0xff {
        19 => StoreError::Conflict(msg), // SQLITE_CONSTRAINT and its extended codes
        5 | 6 => StoreError::Unavailable(msg), // SQLITE_BUSY, SQLITE_LOCKED
        _ => StoreError::Internal(format!("{code}: {msg}")),
    }
}

/// Now, at the microsecond precision the stores keep.
fn now() -> DateTime<Utc> {
    let t = Utc::now();
    DateTime::from_timestamp_micros(t.timestamp_micros()).unwrap_or(t)
}

fn stamp(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Micros, true)
}

fn json(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).expect("JSON values always serialize")
}

fn get<T: DeserializeOwned>(r: &SqliteRow, col: &str) -> Result<T, StoreError> {
    let text: String = r.try_get(col).map_err(decode)?;
    serde_json::from_str(&text).map_err(|e| decode(format!("{col}: {e}")))
}

fn get_opt<T: DeserializeOwned>(r: &SqliteRow, col: &str) -> Result<Option<T>, StoreError> {
    let text: Option<String> = r.try_get(col).map_err(decode)?;
    text.map(|t| serde_json::from_str(&t).map_err(|e| decode(format!("{col}: {e}"))))
        .transpose()
}

fn optional_time(r: &SqliteRow, col: &str) -> Result<Option<DateTime<Utc>>, StoreError> {
    let text: Option<String> = r.try_get(col).map_err(decode)?;
    text.map(|s| {
        DateTime::parse_from_rfc3339(&s)
            .map(|x| x.with_timezone(&Utc))
            .map_err(|e| decode(format!("{col}: {e}")))
    })
    .transpose()
}

fn time(r: &SqliteRow, col: &str) -> Result<DateTime<Utc>, StoreError> {
    let text: String = r.try_get(col).map_err(decode)?;
    DateTime::parse_from_rfc3339(&text)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| decode(format!("{col}: {e}")))
}

const CONTRACT_COLUMNS: &str = "id, tenant_id, project_id, thread_id, version, digest, \
     author_model, checks, obligations, decision_refs, content_hashes, frozen_at";

fn contract_from_row(r: &SqliteRow) -> Result<StoredContract, StoreError> {
    Ok(StoredContract {
        id: r.try_get("id").map_err(decode)?,
        contract: NewContract {
            key: ContractKey {
                tenant: r.try_get("tenant_id").map_err(decode)?,
                project: r.try_get("project_id").map_err(decode)?,
                thread: r.try_get("thread_id").map_err(decode)?,
                version: r.try_get::<i64, _>("version").map_err(decode)? as u32,
            },
            digest: r.try_get("digest").map_err(decode)?,
            author_model: r.try_get("author_model").map_err(decode)?,
            checks: get(r, "checks")?,
            decision_refs: get(r, "decision_refs")?,
            content_hashes: get(r, "content_hashes")?,
        },
        obligations: get(r, "obligations")?,
        frozen_at: time(r, "frozen_at")?,
    })
}

const ATTEMPT_COLUMNS: &str = "id, thread_id, contract_id, tenant_id, project_id, \
     principal_issuer, principal_subject, model_provider, model_version, generation_settings, \
     toolset_version, shim_policy_version, active_shims, environment_id, input_artifact_digest, \
     budget, kind, cost_usd, duration_secs, started_at";

fn work_from_row(r: &SqliteRow) -> Result<AttemptWork, StoreError> {
    Ok(AttemptWork {
        kind: r.try_get("kind").map_err(decode)?,
        cost_usd: r.try_get("cost_usd").map_err(decode)?,
        duration_secs: r.try_get("duration_secs").map_err(decode)?,
    })
}

fn attempt_from_row(r: &SqliteRow) -> Result<StoredAttempt, StoreError> {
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
            generation_settings: get_opt(r, "generation_settings")?,
            toolset_version: r.try_get("toolset_version").map_err(decode)?,
            shim_policy_version: r.try_get("shim_policy_version").map_err(decode)?,
            active_shims: get(r, "active_shims")?,
            environment_id: r.try_get("environment_id").map_err(decode)?,
            input_artifact_digest: r.try_get("input_artifact_digest").map_err(decode)?,
            budget: get_opt(r, "budget")?,
        },
        work: work_from_row(r)?,
        started_at: time(r, "started_at")?,
    })
}

const EVIDENCE_COLUMNS: &str = "id, contract_id, obligation_id, attempt_id, artifact_digest, \
     environment_id, procedure_id, procedure_version, producer_identity, tenant_id, \
     principal_issuer, principal_subject, check_run_id, observation, limitations, \
     collection_status, artifact_match, collected_at";

fn evidence_from_row(r: &SqliteRow) -> Result<StoredEvidence, StoreError> {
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
            observation: get(r, "observation")?,
            limitations: get(r, "limitations")?,
            collection_status: r.try_get("collection_status").map_err(decode)?,
            artifact_match: r.try_get("artifact_match").map_err(decode)?,
        },
        collected_at: time(r, "collected_at")?,
    })
}

async fn insert_evidence_row<'c>(
    ex: impl sqlx::SqliteExecutor<'c>,
    e: &NewEvidence,
) -> Result<StoredEvidence, StoreError> {
    let row = sqlx::query(&format!(
        "INSERT INTO evidence
             (contract_id, obligation_id, attempt_id, artifact_digest, environment_id,
              procedure_id, procedure_version, producer_identity, tenant_id,
              principal_issuer, principal_subject, check_run_id, observation, limitations,
              collection_status, artifact_match, collected_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
         RETURNING {EVIDENCE_COLUMNS}"
    ))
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
    .bind(json(&e.observation))
    .bind(json(&e.limitations))
    .bind(&e.collection_status)
    .bind(e.artifact_match)
    .bind(stamp(&now()))
    .fetch_one(ex)
    .await
    .map_err(write_err)?;
    evidence_from_row(&row)
}

async fn insert_attempt_row<'c>(
    ex: impl sqlx::SqliteExecutor<'c>,
    a: &NewAttempt,
    w: &AttemptWork,
) -> Result<StoredAttempt, StoreError> {
    w.validate().map_err(|m| StoreError::Refused(m.into()))?;
    let row = sqlx::query(&format!(
        "INSERT INTO attempts
             (id, thread_id, contract_id, tenant_id, project_id, principal_issuer,
              principal_subject, model_provider, model_version, generation_settings,
              toolset_version, shim_policy_version, active_shims, environment_id,
              input_artifact_digest, budget, kind, cost_usd, duration_secs, started_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
         RETURNING {ATTEMPT_COLUMNS}"
    ))
    .bind(&a.id)
    .bind(&a.thread_id)
    .bind(a.contract_id)
    .bind(&a.tenant_id)
    .bind(&a.project_id)
    .bind(&a.principal_issuer)
    .bind(&a.principal_subject)
    .bind(&a.model_provider)
    .bind(&a.model_version)
    .bind(a.generation_settings.as_ref().map(json))
    .bind(&a.toolset_version)
    .bind(&a.shim_policy_version)
    .bind(json(&a.active_shims))
    .bind(&a.environment_id)
    .bind(&a.input_artifact_digest)
    .bind(a.budget.as_ref().map(json))
    .bind(&w.kind)
    .bind(w.cost_usd)
    .bind(w.duration_secs)
    .bind(stamp(&now()))
    .fetch_one(ex)
    .await
    .map_err(write_err)?;
    attempt_from_row(&row)
}

/// Register an artifact unless its organization already has; the first
/// descriptor is kept.
async fn register_artifact<'c>(
    ex: impl sqlx::SqliteExecutor<'c>,
    a: &NewArtifact,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO artifacts
             (artifact_digest, kind, ref, thread_id, tenant_id, principal_issuer,
              principal_subject, recorded_at)
         VALUES (?,?,?,?,?,?,?,?)
         ON CONFLICT (tenant_id, artifact_digest) DO NOTHING",
    )
    .bind(&a.artifact_digest)
    .bind(&a.kind)
    .bind(&a.reference)
    .bind(&a.thread_id)
    .bind(&a.tenant_id)
    .bind(&a.principal_issuer)
    .bind(&a.principal_subject)
    .bind(stamp(&now()))
    .execute(ex)
    .await
    .map_err(write_err)?;
    Ok(())
}

/// Insert a verdict and its per-obligation rows, in the caller's transaction,
/// as `revision`: the first, or the one `redo` asks for. `attempt_id` is the
/// attempt of the run that issued it, if a run did.
async fn insert_verdict_rows(
    tx: &mut sqlx::SqliteConnection,
    v: NewVerdict,
    revision: i32,
    redo: Option<Redo>,
    attempt_id: Option<&str>,
) -> Result<StoredVerdict, StoreError> {
    let (revises, redo_reason) = match redo {
        Some(redo) => (Some(redo.revises), Some(redo.reason)),
        None => (None, None),
    };
    let issued_at = now();
    let id: i64 = sqlx::query(
        "INSERT INTO verdicts
             (contract_id, contract_version, artifact_digest, environment_id,
              evaluator_version, decision, accepted_scope, limitations, next_action,
              runner_id, tenant_id, principal_issuer, principal_subject, issued_at,
              revision, revises, redo_reason, attempt_id)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
         RETURNING id",
    )
    .bind(v.contract_id)
    .bind(v.contract_version)
    .bind(&v.artifact_digest)
    .bind(&v.environment_id)
    .bind(&v.evaluator_version)
    .bind(&v.decision)
    .bind(v.accepted_scope.as_ref().map(json))
    .bind(json(&v.limitations))
    .bind(&v.next_action)
    .bind(&v.runner_id)
    .bind(&v.tenant_id)
    .bind(&v.principal_issuer)
    .bind(&v.principal_subject)
    .bind(stamp(&issued_at))
    .bind(revision)
    .bind(revises)
    .bind(&redo_reason)
    .bind(attempt_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(write_err)?
    .try_get("id")
    .map_err(decode)?;
    for o in &v.obligations {
        sqlx::query(
            "INSERT INTO verdict_obligations
                 (verdict_id, tenant_id, obligation_id, state, evidence_ids, reason)
             VALUES (?,?,?,?,?,?)",
        )
        .bind(id)
        .bind(&v.tenant_id)
        .bind(&o.obligation_id)
        .bind(&o.state)
        .bind(json(&o.evidence_ids))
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
    tx: &mut sqlx::SqliteConnection,
    v: &NewVerdict,
) -> Result<Option<(i64, i32)>, sqlx::Error> {
    let newest = sqlx::query(
        "SELECT id, revision FROM verdicts
         WHERE contract_id=? AND contract_version=? AND artifact_digest=?
           AND evaluator_version=? AND environment_id=?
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
    tx: &mut sqlx::SqliteConnection,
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
         SELECT 1 FROM verdicts later
         WHERE later.contract_id = v.contract_id
           AND later.contract_version = v.contract_version
           AND later.artifact_digest = v.artifact_digest
           AND later.evaluator_version = v.evaluator_version
           AND later.environment_id = v.environment_id
           AND later.revision > v.revision)";

impl SqliteStore {
    /// Verdicts from header rows selected with `VERDICT_COLUMNS`, in the same
    /// order, each with its per-obligation rows (loaded in one query).
    async fn verdicts_from_rows(
        &self,
        rows: Vec<SqliteRow>,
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
             FROM verdict_obligations
             WHERE verdict_id IN (SELECT value FROM json_each(?)) ORDER BY id",
        )
        .bind(json(&ids))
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
                    evidence_ids: get(&r, "evidence_ids")?,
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
                        environment_id: h.try_get("environment_id").map_err(decode)?,
                        evaluator_version: h.try_get("evaluator_version").map_err(decode)?,
                        decision: h.try_get("decision").map_err(decode)?,
                        accepted_scope: get_opt(h, "accepted_scope")?,
                        limitations: get(h, "limitations")?,
                        next_action: h.try_get("next_action").map_err(decode)?,
                        runner_id: h.try_get("runner_id").map_err(decode)?,
                        tenant_id: h.try_get("tenant_id").map_err(decode)?,
                        principal_issuer: h.try_get("principal_issuer").map_err(decode)?,
                        principal_subject: h.try_get("principal_subject").map_err(decode)?,
                        obligations: by_verdict.remove(&id).unwrap_or_default(),
                    },
                    issued_at: time(h, "issued_at")?,
                    revision: h.try_get("revision").map_err(decode)?,
                    revises: h.try_get("revises").map_err(decode)?,
                    redo_reason: h.try_get("redo_reason").map_err(decode)?,
                })
            })
            .collect()
    }
}

async fn write_outcome<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    o: NewOutcome,
) -> Result<StoredOutcome, StoreError> {
    let recorded_at = now();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO outcomes
                 (tenant_id, verdict_id, label, source, cites, note, trace_event_id,
                  principal_issuer, principal_subject, recorded_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10
             WHERE EXISTS (SELECT 1 FROM verdicts
                           WHERE tenant_id = ?1 AND id = ?2 AND decision = ?11)
             ON CONFLICT (trace_event_id) DO NOTHING
             RETURNING id",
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
    .bind(stamp(&recorded_at))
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
        id,
        outcome: o,
        recorded_at,
    })
}

async fn read_outcomes<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    tenant_id: &str,
    verdict_id: i64,
) -> Result<Vec<StoredOutcome>, StoreError> {
    sqlx::query(
        "SELECT id, tenant_id, verdict_id, label, source, cites, note, trace_event_id,
                    principal_issuer, principal_subject, recorded_at
             FROM outcomes WHERE tenant_id = ? AND verdict_id = ? ORDER BY id",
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
            recorded_at: time(r, "recorded_at")?,
        })
    })
    .collect()
}

#[async_trait]
impl Store for SqliteStore {
    async fn change_verdicts(&self, b: &crate::ChangeVerdict) -> Result<Vec<i64>, StoreError> {
        sqlx::query_scalar("SELECT v.id FROM verdicts v JOIN attempts a ON a.tenant_id=v.tenant_id AND a.id=v.attempt_id WHERE v.tenant_id=? AND json_extract(a.generation_settings, '$._oss_verdict_change.project')=? AND json_extract(a.generation_settings, '$._oss_verdict_change.thread')=? AND json_extract(a.generation_settings, '$._oss_verdict_change.repository')=? AND json_extract(a.generation_settings, '$._oss_verdict_change.head')=? ORDER BY v.id")
          .bind(&b.tenant_id).bind(&b.project_id).bind(&b.thread_id).bind(&b.repository_id).bind(&b.head_sha)
          .fetch_all(&self.pool).await.map_err(unavailable)
    }
    async fn ping(&self) -> Result<(), StoreError> {
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map(|_| ())
            .map_err(unavailable)
    }

    async fn close(&self) -> Result<(), StoreError> {
        // Fold the write-ahead log into the database file first, so the file
        // alone holds every record whatever other connections do. Closing
        // the last connection does it too, but connections closing at once,
        // or one still reading, leave it undone. FULL waits (up to the busy
        // timeout) only for a writer or a reader of an older snapshot;
        // TRUNCATE would also wait out readers of the latest one. Still busy
        // after that, another process holds the file and folds in the rest
        // when it closes.
        let checkpoint = sqlx::query("PRAGMA wal_checkpoint(FULL)")
            .fetch_one(&self.pool)
            .await;
        self.pool.close().await;
        match checkpoint {
            Ok(_) => Ok(()),
            Err(e) if is_busy(&e) => Ok(()),
            Err(e) => Err(StoreError::Internal(format!(
                "the write-ahead log could not be folded into the file: {e}"
            ))),
        }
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
        let row = sqlx::query(&format!(
            "INSERT INTO eval_contracts
                 (tenant_id, project_id, thread_id, version, digest, author_model,
                  checks, obligations, decision_refs, content_hashes, frozen_at)
             VALUES (?,?,?,?,?,?,?,?,?,?,?)
             RETURNING {CONTRACT_COLUMNS}"
        ))
        .bind(&c.key.tenant)
        .bind(&c.key.project)
        .bind(&c.key.thread)
        .bind(c.key.version as i64)
        .bind(&c.digest)
        .bind(&c.author_model)
        .bind(json(&c.checks))
        .bind(json(&obligations))
        .bind(json(&c.decision_refs))
        .bind(json(&c.content_hashes))
        .bind(stamp(&now()))
        .fetch_one(&self.pool)
        .await
        .map_err(write_err)?;
        contract_from_row(&row)
    }

    async fn get_contract(&self, k: &ContractKey) -> Result<Option<StoredContract>, StoreError> {
        let row = sqlx::query(&format!(
            "SELECT {CONTRACT_COLUMNS} FROM eval_contracts
             WHERE tenant_id=? AND project_id=? AND thread_id=? AND version=?"
        ))
        .bind(&k.tenant)
        .bind(&k.project)
        .bind(&k.thread)
        .bind(k.version as i64)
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
        let row = sqlx::query(&format!(
            "SELECT {CONTRACT_COLUMNS} FROM eval_contracts WHERE tenant_id=? AND id=?"
        ))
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
        // Stamps compare as text.
        sqlx::query(
            "SELECT a.model_version, a.toolset_version, a.kind, a.cost_usd, a.duration_secs,
                    v.decision,
                    EXISTS (SELECT 1 FROM outcomes o
                            WHERE o.tenant_id = a.tenant_id AND o.verdict_id = v.id
                              AND o.label = 'boomerang') AS boomerang
             FROM attempts a
             LEFT JOIN verdicts v ON v.tenant_id = a.tenant_id AND v.attempt_id = a.id
             WHERE a.tenant_id = ? AND a.started_at >= ?",
        )
        .bind(tenant_id)
        .bind(stamp(&since))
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
        let row = sqlx::query(&format!(
            "SELECT {ATTEMPT_COLUMNS} FROM attempts WHERE tenant_id=? AND id=?"
        ))
        .bind(tenant_id)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?;
        row.map(|r| attempt_from_row(&r)).transpose()
    }

    async fn insert_artifact(&self, a: NewArtifact) -> Result<StoredArtifact, StoreError> {
        let recorded_at = now();
        sqlx::query(
            "INSERT INTO artifacts
                 (artifact_digest, kind, ref, thread_id, tenant_id, principal_issuer,
                  principal_subject, recorded_at)
             VALUES (?,?,?,?,?,?,?,?)",
        )
        .bind(&a.artifact_digest)
        .bind(&a.kind)
        .bind(&a.reference)
        .bind(&a.thread_id)
        .bind(&a.tenant_id)
        .bind(&a.principal_issuer)
        .bind(&a.principal_subject)
        .bind(stamp(&recorded_at))
        .execute(&self.pool)
        .await
        .map_err(write_err)?;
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
        tx.commit().await.map_err(write_err)?;
        Ok(stored)
    }

    async fn query_evidence(&self, f: &EvidenceFilter) -> Result<Vec<StoredEvidence>, StoreError> {
        let rows = sqlx::query(&format!(
            "SELECT {EVIDENCE_COLUMNS} FROM evidence
             WHERE tenant_id=?1 AND contract_id=?2
               AND (?3 IS NULL OR obligation_id=?3)
               AND (?4 IS NULL OR artifact_digest=?4)
             ORDER BY id"
        ))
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
        let rows = sqlx::query(&format!(
            "SELECT {EVIDENCE_COLUMNS} FROM evidence
             WHERE id IN (SELECT MAX(id) FROM evidence
                          WHERE tenant_id=?1 AND contract_id=?2 AND procedure_id IS NOT NULL
                            AND (?3 IS NULL OR environment_id=?3)
                          GROUP BY procedure_id)
             ORDER BY id"
        ))
        .bind(tenant_id)
        .bind(contract_id)
        .bind(environment_id)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        rows.iter().map(evidence_from_row).collect()
    }

    async fn record_run(&self, run: NewRun) -> Result<StoredRun, StoreError> {
        // IMMEDIATE takes the write lock now, waiting its turn behind another
        // writer (another process included). A transaction that read first
        // and wrote later would instead fail at once when another writer had
        // committed in between.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(write_err)?;
        let revision = newest_revision(&mut tx, &run.verdict)
            .await
            .map_err(write_err)
            .and_then(|newest| next_revision(newest, run.redo.as_ref()));
        let stored = match revision {
            Ok(revision) => insert_run(&mut tx, run, revision).await,
            Err(refused) => Err(refused),
        };
        // A refused run is taken back now, not when the connection is next
        // used, so it holds nothing another writer waits for.
        match stored {
            Ok(stored) => {
                tx.commit().await.map_err(write_err)?;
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
        tx.commit().await.map_err(write_err)?;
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
             FROM verdicts v JOIN eval_contracts c ON c.id = v.contract_id
             WHERE c.tenant_id=? AND c.project_id=? AND c.thread_id=? AND c.version=?
               AND v.artifact_digest=? AND v.environment_id=? AND v.evaluator_version=?
             ORDER BY v.revision DESC LIMIT 1"
        ))
        .bind(&key.tenant)
        .bind(&key.project)
        .bind(&key.thread)
        .bind(key.version as i64)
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
             FROM verdicts v
             JOIN eval_contracts c ON c.tenant_id = v.tenant_id AND c.id = v.contract_id
             WHERE v.tenant_id = ?1 AND (?3 IS NULL OR v.id < ?3)
               AND EXISTS (SELECT 1 FROM json_each(c.obligations) o
                           WHERE json_type(o.value, '$.decision_ref') = 'text'
                             AND json_extract(o.value, '$.decision_ref') = ?2
                             AND json_type(o.value, '$.id') = 'text')
             ORDER BY v.id DESC LIMIT ?4"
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
            "SELECT {VERDICT_COLUMNS} FROM verdicts v WHERE v.tenant_id = ? AND v.id = ?"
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
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;

        let (eligible, current): (bool, bool) = sqlx::query_as(&format!(
            "SELECT count(*) = 2 AND count(DISTINCT v.artifact_digest) = 2
                    AND count(DISTINCT c.project_id) = 1,
                    count(CASE WHEN {NEWEST_REVISION} THEN 1 END) = 2
             FROM verdicts v JOIN eval_contracts c ON c.id = v.contract_id
             WHERE v.tenant_id = ?1 AND v.id IN (?2,?3) AND v.decision='accept'"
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
             FROM outcomes WHERE tenant_id=?1 AND label='boomerang'",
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
        observed_before: DateTime<Utc>,
        limit: u32,
    ) -> Result<ObservedAccepts, StoreError> {
        // One piece of work per (contract, files): its first accept, and the
        // first of its accepts that came back, among the verdicts that
        // count. Stamps compare as text.
        let work = format!(
            "WITH follow_up AS (
                 SELECT verdict_id,
                        min(CASE WHEN label = 'boomerang' THEN recorded_at END) AS corrected_at,
                        max(CASE WHEN label = 'clean' THEN recorded_at END) AS clean_at
                 FROM outcomes WHERE tenant_id = ?1 GROUP BY verdict_id),
             work AS (
                 SELECT min(v.issued_at) AS first_at, min(v.id) AS first_id,
                        min(CASE WHEN f.corrected_at IS NOT NULL THEN v.id END) AS boomerang_id,
                        min(f.corrected_at) AS corrected_at, max(f.clean_at) AS clean_at
                 FROM verdicts v LEFT JOIN follow_up f ON f.verdict_id = v.id
                 WHERE v.tenant_id = ?1 AND v.decision = ?2 AND {NEWEST_REVISION}
                 GROUP BY v.contract_id, v.artifact_digest)"
        );
        let before = stamp(&observed_before);
        // One snapshot. Rank the two age groups independently so recent
        // work cannot displace older items from the windowed sample.
        // Count pending items before applying the row limit.
        let rows = sqlx::query(&format!(
            "{work}, ranked AS (
                 SELECT *,
                     row_number() OVER (PARTITION BY (first_at > ?3)
                                        ORDER BY first_at DESC, first_id DESC) AS position_in_group,
                     count(CASE WHEN first_at > ?3 THEN 1 END) OVER () AS pending,
                     count(CASE WHEN first_at > ?3 THEN boomerang_id END) OVER () AS came_back
                 FROM work)
             SELECT * FROM ranked WHERE position_in_group <= ?4
             ORDER BY first_at DESC, first_id DESC"
        ))
        .bind(tenant_id)
        .bind(ACCEPT)
        .bind(&before)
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
                first_at: time(r, "first_at")?,
                corrected_at: optional_time(r, "corrected_at")?,
                clean_at: optional_time(r, "clean_at")?,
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
        at: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<TraceAccept>, StoreError> {
        // The newest per organization, among the verdicts that count; an
        // attempt on its contract's own thread is not on a trace thread.
        sqlx::query(&format!(
            "SELECT tenant_id, id FROM (
                 SELECT v.tenant_id, v.id, v.issued_at,
                        row_number() OVER (PARTITION BY v.tenant_id
                                           ORDER BY v.issued_at DESC, v.id DESC) AS n
                 FROM verdicts v
                 WHERE v.decision = ?3 AND v.issued_at <= ?2 AND {NEWEST_REVISION}
                   AND (v.tenant_id, v.contract_id, v.artifact_digest) IN (
                       SELECT e.tenant_id, e.contract_id, e.artifact_digest
                       FROM attempts a
                       JOIN eval_contracts c ON c.tenant_id = a.tenant_id AND c.id = a.contract_id
                       JOIN evidence e ON e.tenant_id = a.tenant_id AND e.attempt_id = a.id
                                       AND e.contract_id = a.contract_id
                       WHERE a.thread_id = ?1 AND a.thread_id <> c.thread_id)
             ) newest WHERE n = 1
             ORDER BY issued_at DESC, id DESC LIMIT ?4"
        ))
        .bind(thread)
        .bind(stamp(&at))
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
        // Claim atomically; a key left in progress past the five-minute lease
        // (its request died) is reclaimed instead of blocking forever.
        let now = Utc::now().timestamp();
        let inserted = sqlx::query(
            "INSERT INTO idempotency_keys (scope, key, request_hash, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (scope, key) DO UPDATE
                 SET request_hash = excluded.request_hash, created_at = excluded.created_at
                 WHERE idempotency_keys.status_code IS NULL
                   AND idempotency_keys.created_at < ?4 - 300",
        )
        .bind(s)
        .bind(k)
        .bind(h)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(write_err)?;
        if inserted.rows_affected() == 1 {
            return Ok(IdemClaim::New);
        }
        let row = sqlx::query(
            "SELECT request_hash, status_code FROM idempotency_keys WHERE scope=? AND key=?",
        )
        .bind(s)
        .bind(k)
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?;
        let Some(row) = row else {
            return Ok(IdemClaim::InProgress);
        };
        let hash: String = row.try_get("request_hash").map_err(decode)?;
        let status: Option<i64> = row.try_get("status_code").map_err(decode)?;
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
            "UPDATE idempotency_keys SET status_code=?3, completed_at=?4
             WHERE scope=?1 AND key=?2",
        )
        .bind(s)
        .bind(k)
        .bind(st as i64)
        .bind(Utc::now().timestamp())
        .execute(&self.pool)
        .await
        .map_err(write_err)?;
        match done.rows_affected() {
            1 => Ok(()),
            _ => Err(StoreError::Internal(
                "idempotency key vanished before completion".into(),
            )),
        }
    }

    async fn idem_release(&self, s: &str, k: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM idempotency_keys WHERE scope=? AND key=? AND status_code IS NULL")
            .bind(s)
            .bind(k)
            .execute(&self.pool)
            .await
            .map_err(write_err)?;
        Ok(())
    }
}
