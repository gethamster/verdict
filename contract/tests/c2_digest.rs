//! The contract digest is SHA-256 over JCS-canonical JSON: stable, order-insensitive
//! and sensitive to every field.
use oss_verdict_schema::digest::{contract_digest, contract_digest_bytes, ContractInput};
use proptest::prelude::*;
use serde_json::json;

fn base() -> ContractInput {
    serde_json::from_value(json!({
        "tenant": "team_demo", "project": "proj_demo", "thread": "thr_1", "version": 1,
        "checks": [{"id": "chk_health", "cmd": "cargo test", "expect": "pass"}],
        "decision_refs": ["D-022"],
        "content_hashes": {"contract/tests/c1_health.rs": "ab"}
    }))
    .unwrap()
}

#[test]
fn digest_is_prefixed_sha256() {
    let d = contract_digest(&base()).unwrap();
    assert!(d.starts_with("sha256:") && d.len() == 7 + 64);
}

#[test]
fn reordered_keys_same_digest() {
    let a = br#"{"tenant":"t","project":"p","thread":"x","version":1,"checks":{"a":1,"b":[1,2]},"decision_refs":[],"content_hashes":{}}"#;
    let b = br#"{"content_hashes":{},"decision_refs":[],"checks":{"b":[1,2],"a":1},"version":1,"thread":"x","project":"p","tenant":"t"}"#;
    assert_eq!(
        contract_digest_bytes(a).unwrap(),
        contract_digest_bytes(b).unwrap()
    );
}

#[test]
fn duplicate_keys_rejected() {
    let top = br#"{"tenant":"t","tenant":"u","project":"p","thread":"x","version":1,"checks":[],"decision_refs":[],"content_hashes":{}}"#;
    let nested = br#"{"tenant":"t","project":"p","thread":"x","version":1,"checks":{"a":1,"a":2},"decision_refs":[],"content_hashes":{}}"#;
    assert!(contract_digest_bytes(top).is_err());
    assert!(contract_digest_bytes(nested).is_err());
}

#[test]
fn identity_fields_change_digest() {
    let d0 = contract_digest(&base()).unwrap();
    for f in [
        |c: &mut ContractInput| c.tenant.push('x'),
        |c: &mut ContractInput| c.project.push('x'),
        |c: &mut ContractInput| c.thread.push('x'),
        |c: &mut ContractInput| c.version += 1,
        |c: &mut ContractInput| c.decision_refs.push("D-010".into()),
        |c: &mut ContractInput| {
            c.content_hashes.insert("f".into(), "00".into());
        },
    ] {
        let mut c = base();
        f(&mut c);
        assert_ne!(contract_digest(&c).unwrap(), d0);
    }
}

proptest! {
    #[test]
    fn changed_check_changes_digest(a in "[a-z]{1,12}", b in "[a-z]{1,12}") {
        prop_assume!(a != b);
        let mut x = base();
        x.checks = json!([{"id": a}]);
        let mut y = base();
        y.checks = json!([{"id": b}]);
        prop_assert_ne!(contract_digest(&x).unwrap(), contract_digest(&y).unwrap());
    }

    #[test]
    fn digest_is_deterministic(t in "\\PC{0,16}", v in 1u32..1000) {
        let mut x = base();
        x.tenant = t;
        x.version = v;
        prop_assert_eq!(contract_digest(&x).unwrap(), contract_digest(&x.clone()).unwrap());
    }
}
