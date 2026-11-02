//! sqlx Postgres implementation (skeleton). Uses runtime queries so the
//! crate builds without a live database.

use crate::canon::{EventFact, SpanFact};
use crate::fact::{Checkpoint, FactStore, SpanConflict, UpsertOutcome};
use crate::{ContractKey, IdemClaim, NewContract, Store, StoreError, StoredContract};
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

    async fn insert_contract(&self, _c: NewContract) -> Result<StoredContract, StoreError> {
        Err(StoreError::NotImplemented(
            "PgStore::insert_contract (M1 card)",
        ))
    }

    async fn get_contract(&self, _k: &ContractKey) -> Result<Option<StoredContract>, StoreError> {
        Err(StoreError::NotImplemented(
            "PgStore::get_contract (M1 card)",
        ))
    }

    async fn idem_claim(&self, _s: &str, _k: &str, _h: &str) -> Result<IdemClaim, StoreError> {
        Err(StoreError::NotImplemented("PgStore::idem_claim (M1 card)"))
    }

    async fn idem_complete(&self, _s: &str, _k: &str, _st: u16) -> Result<(), StoreError> {
        Err(StoreError::NotImplemented(
            "PgStore::idem_complete (M1 card)",
        ))
    }

    async fn idem_release(&self, _s: &str, _k: &str) -> Result<(), StoreError> {
        Err(StoreError::NotImplemented(
            "PgStore::idem_release (M1 card)",
        ))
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
