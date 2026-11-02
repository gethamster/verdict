//! Storage for oss-verdict' own tables (Postgres via sqlx) plus a read-only
//! seam over raw OTel data in ClickHouse.

pub mod canon;
pub mod fact;
pub mod mem;
pub mod otel;
pub mod otlp;
pub mod pg;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub use fact::{
    ingest, Checkpoint, FactStore, IngestStats, MemFactStore, SpanConflict, UpsertOutcome,
};
pub use mem::MemStore;
pub use otel::{ClickHouseOtelReader, OtelReader, SpanRow};
pub use pg::{PgFactStore, PgStore};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("store unavailable: {0}")]
    Unavailable(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("not implemented: {0}")]
    NotImplemented(&'static str),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContractKey {
    pub tenant: String,
    pub project: String,
    pub thread: String,
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewContract {
    pub key: ContractKey,
    pub digest: String,
    pub author_model: String,
    pub checks: serde_json::Value,
    pub decision_refs: Vec<String>,
    pub content_hashes: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredContract {
    pub id: i64,
    #[serde(flatten)]
    pub contract: NewContract,
    pub frozen_at: DateTime<Utc>,
}

/// Result of claiming an Idempotency-Key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdemClaim {
    /// First time seen; caller must `idem_complete` or `idem_release`.
    New,
    /// Same key and same request hash, already completed with this status.
    Replay { status: u16 },
    /// Same key, request still in flight.
    InProgress,
    /// Same key, different request hash.
    Mismatch,
}

#[async_trait]
pub trait Store: Send + Sync + 'static {
    async fn ping(&self) -> Result<(), StoreError>;
    /// Latest applied migration version, if any.
    async fn migration_version(&self) -> Result<Option<i64>, StoreError>;

    /// Insert-only. Fails with `Conflict` if the identity already exists.
    async fn insert_contract(&self, c: NewContract) -> Result<StoredContract, StoreError>;
    async fn get_contract(&self, key: &ContractKey) -> Result<Option<StoredContract>, StoreError>;

    async fn idem_claim(
        &self,
        scope: &str,
        key: &str,
        request_hash: &str,
    ) -> Result<IdemClaim, StoreError>;
    async fn idem_complete(&self, scope: &str, key: &str, status: u16) -> Result<(), StoreError>;
    /// Forget a claim whose request did not succeed, so it can be retried.
    async fn idem_release(&self, scope: &str, key: &str) -> Result<(), StoreError>;
}
