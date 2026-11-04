//! The typed Obligation layer on the eval contract. Pure data;
//! the four-state rules that weigh obligations live in [`crate::verdict`].

use serde::{Deserialize, Serialize};

/// Useful obligation types. These categories guide coverage;
/// they are not a decision input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObligationKind {
    Outcome,
    Preservation,
    Integration,
    Lifecycle,
    Efficiency,
    Provenance,
    Authorization,
    Reversibility,
}

/// Where an obligation came from. Explicit requirements, policy defaults and
/// provisional interpretations are kept distinct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObligationOrigin {
    ExplicitUserRequirement,
    PolicyDefault,
    ProvisionalInterpretation,
}

/// What evidence an obligation requires before it can be supported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceRequirement {
    /// Id of a check/procedure in the contract's opaque `checks`, or a producer
    /// kind.
    pub producer: String,
    /// Coverage the fresh evidence must reach, e.g. "all identified material
    /// disagreements". Free text; evaluated by the collector, not the rules.
    pub required_coverage: String,
    /// A fresh pass below this confidence is inconclusive, not supported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_confidence: Option<f64>,
}

/// A claim that must hold, with its applicability, scope, evidence requirement
/// and acceptance rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Obligation {
    pub id: String,
    pub claim: String,
    pub kind: ObligationKind,
    pub mandatory: bool,
    pub applicability: String,
    pub scope: String,
    pub evidence_requirement: EvidenceRequirement,
    pub acceptance_rule: String,
    pub falsifier: String,
    pub limitations: String,
    pub origin: ObligationOrigin,
    /// The decision this obligation enforces, in whatever scheme the project
    /// uses (a decision-log id, an ADR path, an issue URL). Optional and
    /// skipped when absent, so obligations without it keep their bytes and
    /// every contract frozen before it existed keeps its digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_ref: Option<String>,
}

/// Shape errors in a set of obligations.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ObligationError {
    #[error("duplicate obligation id: {0}")]
    DuplicateId(String),
    #[error("obligation {0} has an empty decision_ref; give the decision it enforces or leave the field out")]
    EmptyDecisionRef(String),
}

/// Reject a set of obligations that shares an `id`, since evidence and verdicts
/// address an obligation by its id, or that names an empty `decision_ref`,
/// which no lookup could match. Called on freeze and folded into the contract
/// digest so a malformed set is never silently accepted.
pub fn validate_obligations(obligations: &[Obligation]) -> Result<(), ObligationError> {
    let mut seen = std::collections::BTreeSet::new();
    for o in obligations {
        if !seen.insert(o.id.as_str()) {
            return Err(ObligationError::DuplicateId(o.id.clone()));
        }
        if o.decision_ref
            .as_deref()
            .is_some_and(|d| d.trim().is_empty())
        {
            return Err(ObligationError::EmptyDecisionRef(o.id.clone()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obl(id: &str) -> Obligation {
        Obligation {
            id: id.into(),
            claim: "c".into(),
            kind: ObligationKind::Preservation,
            mandatory: true,
            applicability: "always".into(),
            scope: "s".into(),
            evidence_requirement: EvidenceRequirement {
                producer: "p".into(),
                required_coverage: "all".into(),
                min_confidence: None,
            },
            acceptance_rule: "r".into(),
            falsifier: "f".into(),
            limitations: "l".into(),
            origin: ObligationOrigin::ExplicitUserRequirement,
            decision_ref: None,
        }
    }

    #[test]
    fn unique_ids_pass_duplicates_fail() {
        assert!(validate_obligations(&[obl("a"), obl("b")]).is_ok());
        assert_eq!(
            validate_obligations(&[obl("a"), obl("a")]),
            Err(ObligationError::DuplicateId("a".into()))
        );
    }

    #[test]
    fn kinds_and_origins_round_trip_snake_case() {
        let o = obl("x");
        let j = serde_json::to_value(&o).unwrap();
        assert_eq!(j["kind"], "preservation");
        assert_eq!(j["origin"], "explicit_user_requirement");
        let back: Obligation = serde_json::from_value(j).unwrap();
        assert_eq!(back, o);
    }

    fn contract_with(o: Obligation) -> crate::digest::ContractInput {
        crate::digest::ContractInput {
            tenant: "t".into(),
            project: "p".into(),
            thread: "x".into(),
            version: 1,
            checks: serde_json::json!([]),
            obligations: vec![o],
            decision_refs: vec![],
            content_hashes: Default::default(),
        }
    }

    #[test]
    fn decision_ref_absent_keeps_the_old_bytes_and_present_is_frozen() {
        use crate::digest::{contract_digest, contract_digest_bytes};
        // Without it, the obligation has no such key, and the digest equals
        // the digest of bytes written before the field existed.
        let without = obl("o1");
        let j = serde_json::to_value(&without).unwrap();
        assert!(j.get("decision_ref").is_none(), "absent must not serialize");
        let old_bytes = serde_json::to_vec(&serde_json::json!({
            "tenant": "t", "project": "p", "thread": "x", "version": 1,
            "checks": [], "obligations": [j], "decision_refs": [], "content_hashes": {}
        }))
        .unwrap();
        let base = contract_digest(&contract_with(without.clone())).unwrap();
        assert_eq!(base, contract_digest_bytes(&old_bytes).unwrap());

        // With it, the value is part of the digest: setting it or changing it
        // changes the digest, and it round-trips.
        let cite = |d: &str| Obligation {
            decision_ref: Some(d.into()),
            ..without.clone()
        };
        let d1 = contract_digest(&contract_with(cite("D-1"))).unwrap();
        let d2 = contract_digest(&contract_with(cite("D-2"))).unwrap();
        assert_ne!(base, d1);
        assert_ne!(d1, d2);
        let back: Obligation =
            serde_json::from_value(serde_json::to_value(cite("D-1")).unwrap()).unwrap();
        assert_eq!(back.decision_ref.as_deref(), Some("D-1"));
    }

    #[test]
    fn empty_decision_ref_is_refused() {
        for empty in ["", "  "] {
            let o = Obligation {
                decision_ref: Some(empty.into()),
                ..obl("o1")
            };
            assert_eq!(
                validate_obligations(&[o.clone()]),
                Err(ObligationError::EmptyDecisionRef("o1".into()))
            );
            assert!(crate::digest::contract_digest(&contract_with(o)).is_err());
        }
    }
}
