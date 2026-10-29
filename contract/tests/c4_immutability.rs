//! Plan §6.4: contracts are insert-only; a second version is a new row.
//! Needs Postgres: DATABASE_URL=postgres://... cargo test -p oss-verdict-contract -- --ignored
use oss_verdict_store::{pg::MIGRATOR, ContractKey, NewContract, PgStore, Store};

fn key(v: u32) -> ContractKey {
    ContractKey {
        tenant: "t".into(),
        project: "p".into(),
        thread: "x".into(),
        version: v,
    }
}
fn new(v: u32) -> NewContract {
    NewContract {
        key: key(v),
        digest: format!("sha256:{v:064}"),
        author_model: "claude-opus-5.5".into(),
        checks: serde_json::json!([]),
        decision_refs: vec![],
        content_hashes: serde_json::json!({}),
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "needs Postgres via DATABASE_URL; also failing by design until PgStore::insert_contract is implemented"]
async fn insert_only_and_new_version_is_new_row(pool: sqlx::PgPool) {
    let s = PgStore::from_pool(pool.clone());
    let a = s.insert_contract(new(1)).await.unwrap();
    assert!(
        s.insert_contract(new(1)).await.is_err(),
        "same identity rejected"
    );
    let b = s.insert_contract(new(2)).await.unwrap();
    assert_ne!(a.id, b.id);
    let upd = sqlx::query("UPDATE oss_verdict.eval_contracts SET digest = 'x'")
        .execute(&pool)
        .await;
    assert!(upd.is_err(), "UPDATE must be rejected");
    let del = sqlx::query("DELETE FROM oss_verdict.eval_contracts")
        .execute(&pool)
        .await;
    assert!(del.is_err(), "DELETE must be rejected");
    assert_eq!(s.get_contract(&key(1)).await.unwrap().unwrap().id, a.id);
}
