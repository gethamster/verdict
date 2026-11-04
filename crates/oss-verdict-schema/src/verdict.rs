//! The four-state obligation verdict and the gate logic that composes
//! obligations into a delivery decision. Pure: these are the
//! frozen oracle rules, independent of storage or transport.
//!
//! This is the obligation-level judgment, one layer above the per-check
//! Observation (`pass | fail | error | skip`). The two axes are never
//! conflated: a Check yields an [`Observation`]; a [`Verdict`](crate) assigns an
//! obligation one of the four [`ObligationState`]s.

use crate::obligation::Obligation;
use serde::{Deserialize, Serialize};

/// Version of the decision rules in this module, recorded on every Verdict.
/// Bump it whenever a rule below changes, so every stored Verdict says which
/// rules produced it.
pub const EVALUATOR_VERSION: &str = "oss-verdict-evaluator-1";

/// Why `id` cannot name the environment a verdict is judged in, if it cannot.
/// An environment id is part of a verdict's identity and of the URL that reads
/// it back, so it must be non-blank, not `.` or `..` (which URL parsers drop),
/// and free of control characters.
pub fn environment_id_problem(id: &str) -> Option<&'static str> {
    if id.trim().is_empty() {
        Some("must name the environment the evidence was collected in")
    } else if id == "." || id == ".." {
        Some("cannot be `.` or `..`")
    } else if id.chars().any(char::is_control) {
        Some("cannot contain control characters")
    } else {
        None
    }
}

/// The recorded result of a single check or procedure — the Observation axis
///, distinct from the obligation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    Pass,
    Fail,
    Error,
    Skip,
}

/// One Evidence row reduced to what the rules weigh.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EvidenceView {
    /// `artifact_match` holds and the environment matches the evaluated one. A
    /// stale view is invalidated and cannot establish anything.
    pub fresh: bool,
    /// The Observation this view carries.
    pub result: Observation,
    /// Whether collection reached the required coverage for this view.
    pub complete: bool,
    /// Producer confidence, compared against the obligation's `min_confidence`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

/// The four obligation states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObligationState {
    Supported,
    Contradicted,
    Unknown,
    Inconclusive,
}

impl ObligationState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Contradicted => "contradicted",
            Self::Unknown => "unknown",
            Self::Inconclusive => "inconclusive",
        }
    }
}

/// A delivery decision from the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Accept,
    Reject,
    GatherEvidence,
    NeedsClarification,
    Blocked,
}

impl Decision {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Reject => "reject",
            Self::GatherEvidence => "gather_evidence",
            Self::NeedsClarification => "needs_clarification",
            Self::Blocked => "blocked",
        }
    }
}

/// Assign one obligation a state from its Evidence. Only fresh views count,
/// and the rules apply in this order:
///
/// 1. no fresh view: `unknown`;
/// 2. any fresh `fail`: `contradicted`;
/// 3. no fresh `pass` (only `error`/`skip`): `unknown`;
/// 4. any `error`/`skip`, partial coverage or confidence below the
///    obligation's `min_confidence`: `inconclusive`;
/// 5. otherwise `supported`.
///
/// `unknown` = no valid observation to weigh; `inconclusive` = observations
/// exist but are insufficient, partial or contradictory. `error`/`skip`
/// (could-not-run) with nothing else is unknown; a partial, low-confidence or
/// mixed run is inconclusive.
pub fn obligation_state(obligation: &Obligation, views: &[EvidenceView]) -> ObligationState {
    let fresh: Vec<&EvidenceView> = views.iter().filter(|v| v.fresh).collect();

    // unknown: no fresh observation exists (absent, or every view invalidated).
    if fresh.is_empty() {
        return ObligationState::Unknown;
    }

    // contradicted: a fresh view meets the falsifier (a check result = fail). A
    // mandatory failure is never offset by other strengths.
    if fresh.iter().any(|v| v.result == Observation::Fail) {
        return ObligationState::Contradicted;
    }

    let any_pass = fresh.iter().any(|v| v.result == Observation::Pass);

    // unknown: every fresh view is a blocked observation (error/skip because a
    // tool/environment/permission was unavailable) — nothing valid to weigh.
    if !any_pass {
        return ObligationState::Unknown;
    }

    // inconclusive: observations exist but do not resolve the claim.
    let any_blocked = fresh
        .iter()
        .any(|v| matches!(v.result, Observation::Error | Observation::Skip));
    let partial_coverage = fresh.iter().any(|v| !v.complete);
    let below_confidence = match obligation.evidence_requirement.min_confidence {
        Some(min) => !fresh.iter().all(|v| v.confidence.is_some_and(|c| c >= min)),
        None => false,
    };
    if any_blocked || partial_coverage || below_confidence {
        return ObligationState::Inconclusive;
    }

    // supported: the defined acceptance requirement is met (not universally
    // proven) — every fresh view passed, coverage is complete, confidence holds.
    ObligationState::Supported
}

/// One obligation's state plus whether it is mandatory, as seen by the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObligationOutcome {
    pub mandatory: bool,
    pub state: ObligationState,
}

/// Compose obligation states into a delivery decision over **mandatory**
/// obligations only. Optional obligations are recorded but never
/// block acceptance, and a mandatory failure is never offset by unrelated
/// supported obligations: states are never averaged.
///
/// With no mandatory obligation the result is `Accept`; callers that must not
/// accept vacuously check for that first, as the verdict endpoint does.
/// `NeedsClarification` and `Blocked` are never returned here; they are
/// reserved for callers that know why evidence is missing.
pub fn compose(outcomes: &[ObligationOutcome]) -> Decision {
    let mandatory = || outcomes.iter().filter(|o| o.mandatory);
    if mandatory().any(|o| o.state == ObligationState::Contradicted) {
        Decision::Reject
    } else if mandatory().any(|o| {
        matches!(
            o.state,
            ObligationState::Unknown | ObligationState::Inconclusive
        )
    }) {
        Decision::GatherEvidence
    } else {
        Decision::Accept
    }
}

// The single-rule cases are pinned by contract/tests/c8 and c9; these pin how
// the rules combine.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::obligation::{EvidenceRequirement, ObligationKind, ObligationOrigin};
    use Observation::{Error, Fail, Pass};

    fn obl(min_confidence: Option<f64>) -> Obligation {
        Obligation {
            id: "o".into(),
            claim: "c".into(),
            kind: ObligationKind::Outcome,
            mandatory: true,
            applicability: "always".into(),
            scope: "s".into(),
            evidence_requirement: EvidenceRequirement {
                producer: "p".into(),
                required_coverage: "all".into(),
                min_confidence,
            },
            acceptance_rule: "r".into(),
            falsifier: "f".into(),
            limitations: "l".into(),
            origin: ObligationOrigin::ExplicitUserRequirement,
            decision_ref: None,
        }
    }

    fn v(
        fresh: bool,
        result: Observation,
        complete: bool,
        confidence: Option<f64>,
    ) -> EvidenceView {
        EvidenceView {
            fresh,
            result,
            complete,
            confidence,
        }
    }

    fn state(min: Option<f64>, views: &[EvidenceView]) -> ObligationState {
        obligation_state(&obl(min), views)
    }

    #[test]
    fn a_fresh_fail_contradicts_whatever_else_is_present() {
        use ObligationState::Contradicted;
        assert_eq!(
            state(
                None,
                &[v(true, Pass, true, None), v(true, Fail, true, None)]
            ),
            Contradicted
        );
        assert_eq!(
            state(
                None,
                &[v(true, Error, true, None), v(true, Fail, true, None)]
            ),
            Contradicted
        );
        assert_eq!(
            state(None, &[v(true, Fail, false, None)]),
            Contradicted,
            "partial fail"
        );
        assert_eq!(
            state(Some(0.9), &[v(true, Fail, true, Some(0.1))]),
            Contradicted,
            "low-confidence fail"
        );
    }

    #[test]
    fn stale_evidence_cannot_contradict() {
        let views = [v(false, Fail, true, None), v(true, Pass, true, None)];
        assert_eq!(state(None, &views), ObligationState::Supported);
    }

    #[test]
    fn confidence_threshold_is_inclusive_and_missing_confidence_is_insufficient() {
        assert_eq!(
            state(Some(0.8), &[v(true, Pass, true, Some(0.8))]),
            ObligationState::Supported
        );
        assert_eq!(
            state(Some(0.8), &[v(true, Pass, true, None)]),
            ObligationState::Inconclusive
        );
    }

    #[test]
    fn reject_takes_precedence_over_gather_and_optional_never_blocks() {
        use ObligationState::{Contradicted, Unknown};
        let o = |mandatory, state| ObligationOutcome { mandatory, state };
        assert_eq!(
            compose(&[o(true, Unknown), o(true, Contradicted)]),
            Decision::Reject
        );
        assert_eq!(
            compose(&[o(true, Unknown), o(false, Contradicted)]),
            Decision::GatherEvidence
        );
    }

    #[test]
    fn wire_names_match_serde() {
        for s in [
            ObligationState::Supported,
            ObligationState::Contradicted,
            ObligationState::Unknown,
            ObligationState::Inconclusive,
        ] {
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        for d in [
            Decision::Accept,
            Decision::Reject,
            Decision::GatherEvidence,
            Decision::NeedsClarification,
            Decision::Blocked,
        ] {
            assert_eq!(serde_json::to_value(d).unwrap(), d.as_str());
        }
    }

    #[test]
    fn kind_and_origin_never_change_the_decision() {
        let views: [&[EvidenceView]; 7] = [
            &[],
            &[v(true, Pass, true, None)],
            &[v(true, Fail, true, None)],
            &[v(true, Error, true, None)],
            &[v(true, Pass, false, None)],
            &[v(true, Pass, true, Some(0.2))],
            &[v(false, Pass, true, None), v(true, Fail, true, None)],
        ];
        let names = [
            (
                ObligationKind::Outcome,
                ObligationOrigin::ExplicitUserRequirement,
            ),
            (
                ObligationKind::Reversibility,
                ObligationOrigin::PolicyDefault,
            ),
            (
                ObligationKind::parse("security").unwrap(),
                ObligationOrigin::parse("review_finding").unwrap(),
            ),
            (
                ObligationKind::parse("acme:perf").unwrap(),
                ObligationOrigin::parse("signal").unwrap(),
            ),
        ];
        for vs in views {
            let base = obl(Some(0.5));
            let want = obligation_state(&base, vs);
            for (kind, origin) in names.clone() {
                let o = Obligation {
                    kind,
                    origin,
                    ..base.clone()
                };
                let got = obligation_state(&o, vs);
                assert_eq!(got, want, "{vs:?} under {} / {}", o.kind, o.origin);
                assert_eq!(
                    compose(&[ObligationOutcome {
                        mandatory: o.mandatory,
                        state: got
                    }]),
                    compose(&[ObligationOutcome {
                        mandatory: base.mandatory,
                        state: want
                    }])
                );
            }
        }
    }
}
