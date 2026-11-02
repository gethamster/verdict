//! Plan §6.5: migrations apply from empty and are idempotent.
//! Deviation: Postgres, not ClickHouse (storage decision, Oct 29).
use oss_verdict_store::{pg::MIGRATOR, PgStore, Store};

#[sqlx::test(migrations = false)]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn migrations_apply_from_empty_and_are_idempotent(pool: sqlx::PgPool) {
    MIGRATOR.run(&pool).await.unwrap();
    MIGRATOR.run(&pool).await.unwrap();
    let s = PgStore::from_pool(pool);
    assert_eq!(s.migration_version().await.unwrap(), Some(9));
    s.ping().await.unwrap();
}
