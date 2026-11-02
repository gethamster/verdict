//! The typed Obligation layer on the eval contract (harness §5.2). Pure data;
//! the four-state rules that weigh obligations live in [`crate::verdict`].

use serde::{Deserialize, Serialize};

/// Useful obligation types (harness §5.2). These categories guide coverage;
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

/// Where an obligation came from (harness §6.3: keep explicit requirements,
/// policy defaults and provisional interpretations distinct).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObligationOrigin {
    ExplicitUserRequirement,
    PolicyDefault,
    ProvisionalInterpretation,
}

/// What evidence an obligation requires before it can be supported (§5.2).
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
/// and acceptance rule (harness §5.2).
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
}

/// Shape errors in a set of obligations.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ObligationError {
    #[error("duplicate obligation id: {0}")]
    DuplicateId(String),
}

/// Reject a set of obligations that shares an `id` (harness §18.2: an obligation
/// must be addressable). Called on freeze and folded into the contract digest so
/// a malformed set is never silently accepted.
pub fn validate_obligations(obligations: &[Obligation]) -> Result<(), ObligationError> {
    let mut seen = std::collections::BTreeSet::new();
    for o in obligations {
        if !seen.insert(o.id.as_str()) {
            return Err(ObligationError::DuplicateId(o.id.clone()));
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
}
