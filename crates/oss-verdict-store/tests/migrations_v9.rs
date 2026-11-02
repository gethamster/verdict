//! Mirrors frozen contract intent c5 at the M3 version (plan §4.2): migrations
//! apply from empty, are idempotent, and land at version 9. The frozen
//! `contract/tests/c5_migrations.rs` still pins Some(4) and is re-frozen to 9 by
//! the reviewer at the gate; this crate test tracks the implementation side.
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
