//! Mirrors frozen contract intent c7 (plan §4.3): obligations participate in
//! the frozen digest, additively and canonically. Lives here (not in
//! `contract/`) because the implementing session must not author `contract/`.
use oss_verdict_schema::digest::{contract_digest, contract_digest_bytes, ContractInput};
use oss_verdict_schema::obligation::{
    EvidenceRequirement, Obligation, ObligationKind, ObligationOrigin,
};
use serde_json::json;

fn obl(id: &str, claim: &str) -> Obligation {
    Obligation {
        id: id.into(),
        claim: claim.into(),
        kind: ObligationKind::Preservation,
        mandatory: true,
        applicability: "when sources disagree".into(),
        scope: "the supplied source collection".into(),
        evidence_requirement: EvidenceRequirement {
            producer: "independent_review".into(),
            required_coverage: "all identified material disagreements".into(),
            min_confidence: None,
        },
        acceptance_rule: "no material disagreement is silently collapsed".into(),
        falsifier: "a documented disagreement appears as consensus".into(),
        limitations: "does_not_establish_source_truth".into(),
        origin: ObligationOrigin::ExplicitUserRequirement,
    }
}

fn base() -> ContractInput {
    serde_json::from_value(json!({
        "tenant": "t", "project": "p", "thread": "x", "version": 1,
        "checks": [], "decision_refs": [], "content_hashes": {}
    }))
    .unwrap()
}

#[test]
fn empty_obligations_matches_absent() {
    // A struct with obligations: [] must digest identically to raw bytes that
    // never carried the field (skip-if-empty backward compatibility).
    let with_empty = base();
    assert!(with_empty.obligations.is_empty());
    let absent = br#"{"tenant":"t","project":"p","thread":"x","version":1,"checks":[],"decision_refs":[],"content_hashes":{}}"#;
    assert_eq!(
        contract_digest(&with_empty).unwrap(),
        contract_digest_bytes(absent).unwrap()
    );
}

#[test]
fn obligation_claim_changes_digest() {
    let mut a = base();
    a.obligations = vec![obl("o1", "claim A")];
    let mut b = base();
    b.obligations = vec![obl("o1", "claim B")];
    assert_ne!(contract_digest(&a).unwrap(), contract_digest(&b).unwrap());

    // mandatory flip also changes the digest
    let mut c = base();
    let mut o = obl("o1", "claim A");
    o.mandatory = false;
    c.obligations = vec![o];
    assert_ne!(contract_digest(&a).unwrap(), contract_digest(&c).unwrap());
}

#[test]
fn obligation_key_order_irrelevant() {
    // Same obligation, keys in two orders inside the JSON -> same digest (JCS).
    let a = br#"{"tenant":"t","project":"p","thread":"x","version":1,"checks":[],
        "obligations":[{"id":"o1","claim":"c","kind":"preservation","mandatory":true,
        "applicability":"a","scope":"s","evidence_requirement":{"producer":"p","required_coverage":"all"},
        "acceptance_rule":"r","falsifier":"f","limitations":"l","origin":"policy_default"}],
        "decision_refs":[],"content_hashes":{}}"#;
    let b = br#"{"content_hashes":{},"decision_refs":[],
        "obligations":[{"origin":"policy_default","limitations":"l","falsifier":"f","acceptance_rule":"r",
        "evidence_requirement":{"required_coverage":"all","producer":"p"},"scope":"s","applicability":"a",
        "mandatory":true,"kind":"preservation","claim":"c","id":"o1"}],
        "checks":[],"version":1,"thread":"x","project":"p","tenant":"t"}"#;
    assert_eq!(
        contract_digest_bytes(a).unwrap(),
        contract_digest_bytes(b).unwrap()
    );
}

#[test]
fn duplicate_obligation_ids_rejected() {
    let mut c = base();
    c.obligations = vec![obl("dup", "A"), obl("dup", "B")];
    assert!(
        contract_digest(&c).is_err(),
        "duplicate ids must not freeze"
    );
}
