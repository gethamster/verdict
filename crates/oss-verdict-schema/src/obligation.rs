//! The typed Obligation layer on the eval contract. Pure data;
//! the four-state rules that weigh obligations live in [`crate::verdict`].

use serde::{Deserialize, Serialize};

/// The longest name a project may give its own kind or origin.
pub const MAX_NAME_LEN: usize = 64;

/// Whether `s` is a name a project may use for its own kind or origin:
/// lowercase ASCII letters, digits and `_ - . : /`, starting with a letter, at
/// most [`MAX_NAME_LEN`] characters. One spelling per name keeps names stable
/// to search and compare.
pub fn is_valid_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && s.len() <= MAX_NAME_LEN
        && chars.all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.' | ':' | '/')
        })
}

/// A kind or origin name that is not a valid name.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "{field} `{name}` is not a valid name: use lowercase letters, digits and _ - . : /, \
     starting with a letter, at most {MAX_NAME_LEN} characters"
)]
pub struct NameError {
    pub field: &'static str,
    pub name: String,
}

/// An open set of names: the known ones as variants, and any valid name a
/// project defines as `Custom`. Serialized as the bare name, so a known
/// variant has exactly the bytes it had when the set was closed, and a name
/// that matches a known one always parses to the known variant.
macro_rules! open_names {
    ($(#[$doc:meta])* $ty:ident, $field:literal { $($variant:ident => $name:literal,)+ }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub enum $ty {
            $($variant,)+
            /// A name the project defines; always a valid name that is not a
            /// known one when it comes from parsing.
            Custom(String),
        }

        impl $ty {
            /// Every known name, in declaration order.
            pub const KNOWN: &'static [&'static str] = &[$($name),+];

            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $name,)+
                    Self::Custom(name) => name,
                }
            }

            /// Parse a name: a known one, or a valid name of the project's own.
            pub fn parse(name: &str) -> Result<Self, NameError> {
                match name {
                    $($name => Ok(Self::$variant),)+
                    _ if is_valid_name(name) => Ok(Self::Custom(name.to_owned())),
                    _ => Err(NameError {
                        field: $field,
                        name: name.to_owned(),
                    }),
                }
            }
        }

        impl TryFrom<String> for $ty {
            type Error = NameError;
            fn try_from(name: String) -> Result<Self, NameError> {
                Self::parse(&name)
            }
        }

        impl From<$ty> for String {
            fn from(v: $ty) -> String {
                v.as_str().to_owned()
            }
        }

        impl std::fmt::Display for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

open_names! {
    /// What an obligation is about. Kinds guide coverage, so a project can
    /// add its own (`security`, `data-loss`, `acme:perf`); they are never a
    /// decision input.
    ObligationKind, "kind" {
        Outcome => "outcome",
        Preservation => "preservation",
        Integration => "integration",
        Lifecycle => "lifecycle",
        Efficiency => "efficiency",
        Provenance => "provenance",
        Authorization => "authorization",
        Reversibility => "reversibility",
    }
}

open_names! {
    /// Where an obligation came from. Explicit requirements, policy defaults
    /// and provisional interpretations are kept distinct, and a project can
    /// add its own (`review_finding`, `bug_report`, `signal`); never a
    /// decision input.
    ObligationOrigin, "origin" {
        ExplicitUserRequirement => "explicit_user_requirement",
        PolicyDefault => "policy_default",
        ProvisionalInterpretation => "provisional_interpretation",
    }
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

    #[test]
    fn known_kinds_and_origins_serialize_as_before() {
        // The exact bytes the closed enums produced, so every contract frozen
        // before kinds and origins were opened keeps its digest.
        use ObligationKind as K;
        use ObligationOrigin as O;
        let kinds = [
            (K::Outcome, "outcome"),
            (K::Preservation, "preservation"),
            (K::Integration, "integration"),
            (K::Lifecycle, "lifecycle"),
            (K::Efficiency, "efficiency"),
            (K::Provenance, "provenance"),
            (K::Authorization, "authorization"),
            (K::Reversibility, "reversibility"),
        ];
        for (k, name) in kinds.clone() {
            assert_eq!(serde_json::to_string(&k).unwrap(), format!("\"{name}\""));
            assert_eq!(serde_json::from_value::<K>(name.into()).unwrap(), k);
        }
        assert_eq!(K::KNOWN, kinds.map(|(_, n)| n));
        let origins = [
            (O::ExplicitUserRequirement, "explicit_user_requirement"),
            (O::PolicyDefault, "policy_default"),
            (O::ProvisionalInterpretation, "provisional_interpretation"),
        ];
        for (o, name) in origins.clone() {
            assert_eq!(serde_json::to_string(&o).unwrap(), format!("\"{name}\""));
            assert_eq!(serde_json::from_value::<O>(name.into()).unwrap(), o);
        }
        assert_eq!(O::KNOWN, origins.map(|(_, n)| n));
    }

    #[test]
    fn own_kinds_and_origins_round_trip() {
        use crate::digest::contract_digest;
        for name in [
            "security",
            "data-loss",
            "acme:perf",
            "review/missed",
            "a1.b_c",
            "x",
        ] {
            let o = Obligation {
                kind: ObligationKind::parse(name).unwrap(),
                origin: ObligationOrigin::parse(name).unwrap(),
                ..obl("o1")
            };
            let j = serde_json::to_value(&o).unwrap();
            assert_eq!((&j["kind"], &j["origin"]), (&name.into(), &name.into()));
            let back: Obligation = serde_json::from_value(j).unwrap();
            assert_eq!(back, o, "{name} reads back unchanged");
        }
        // A known name is always the known one, never a second custom one.
        assert_eq!(
            serde_json::from_value::<ObligationKind>("outcome".into()).unwrap(),
            ObligationKind::Outcome
        );
        assert_eq!(
            serde_json::from_value::<ObligationOrigin>("policy_default".into()).unwrap(),
            ObligationOrigin::PolicyDefault
        );
        // Different names are different contracts.
        let with = |k: &str| {
            contract_digest(&contract_with(Obligation {
                kind: ObligationKind::parse(k).unwrap(),
                ..obl("o1")
            }))
            .unwrap()
        };
        assert_ne!(with("security"), with("safety"));
        assert_ne!(with("security"), with("preservation"));
        let max = format!("a{}", "b".repeat(MAX_NAME_LEN - 1));
        assert!(
            ObligationKind::parse(&max).is_ok(),
            "{MAX_NAME_LEN} characters"
        );
    }

    #[test]
    fn bad_kind_and_origin_names_are_refused() {
        let too_long = format!("a{}", "b".repeat(MAX_NAME_LEN));
        for bad in [
            "",
            "Security",
            "data loss",
            " outcome",
            "outcome ",
            "1st",
            "-x",
            "_x",
            "naïve",
            "a\u{0}b",
            &too_long,
        ] {
            let k = serde_json::from_value::<ObligationKind>(bad.into()).unwrap_err();
            assert!(
                k.to_string().contains("kind `") && k.to_string().contains("lowercase letters"),
                "{bad:?}: {k}"
            );
            let o = serde_json::from_value::<ObligationOrigin>(bad.into()).unwrap_err();
            assert!(o.to_string().contains("origin `"), "{bad:?}: {o}");
        }
        // Inside an obligation, the message still names the field and rule.
        let mut j = serde_json::to_value(obl("o1")).unwrap();
        j["kind"] = "Data Loss".into();
        let e = serde_json::from_value::<Obligation>(j)
            .unwrap_err()
            .to_string();
        assert!(e.contains("kind `Data Loss` is not a valid name"), "{e}");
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
