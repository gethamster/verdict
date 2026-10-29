//! sqlx Postgres implementation (skeleton). Uses runtime queries so the
//! crate builds without a live database.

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
