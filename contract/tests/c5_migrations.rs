//! Migrations apply to an empty Postgres database, are idempotent, and end at
//! the latest version.
use oss_verdict_store::{pg::MIGRATOR, PgStore, Store};

#[sqlx::test(migrations = false)]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn migrations_apply_from_empty_and_are_idempotent(pool: sqlx::PgPool) {
    MIGRATOR.run(&pool).await.unwrap();
    MIGRATOR.run(&pool).await.unwrap();
    let s = PgStore::from_pool(pool);
    assert_eq!(s.migration_version().await.unwrap(), Some(11));
    s.ping().await.unwrap();
}
