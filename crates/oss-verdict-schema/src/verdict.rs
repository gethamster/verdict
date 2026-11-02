//! The four-state obligation verdict and the gate logic that composes
//! obligations into a delivery decision (harness §10). Pure: these are the
//! frozen oracle rules, independent of storage or transport.
//!
//! This is the obligation-level judgment, one layer above the per-check
//! Observation (`pass | fail | error | skip`). The two axes are never
//! conflated: a Check yields an [`Observation`]; a [`Verdict`](crate) assigns an
//! obligation one of the four [`ObligationState`]s.

use crate::obligation::Obligation;
use serde::{Deserialize, Serialize};

/// Version of the decision rules in this module, recorded on every Verdict.
/// Changing any rule below is a change to the oracle and requires a new plan
/// gate and a re-freeze; the evaluator is never loosened in-session.
pub const EVALUATOR_VERSION: &str = "oss-verdict-evaluator-1";

/// The recorded result of a single check or procedure — the Observation axis
/// (harness §8.1), distinct from the obligation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    Pass,
    Fail,
    Error,
    Skip,
}

/// One Evidence row reduced to what the rules weigh (harness §2.1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EvidenceView {
    /// `artifact_match` holds and the environment matches the evaluated one. A
    /// stale view is invalidated (§8.5) and cannot establish anything.
    pub fresh: bool,
    /// The Observation this view carries.
    pub result: Observation,
    /// Whether collection reached the required coverage for this view.
    pub complete: bool,
    /// Producer confidence, compared against the obligation's `min_confidence`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

/// The four obligation states (harness §10.1).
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

/// A delivery decision from the gate (harness §3.3 / §10.2).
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

/// Assign one obligation a state from its fresh Evidence (harness §10.1,
/// evaluated in the order of §2.2).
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
    // mandatory failure is never offset by other strengths (§10.2).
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
/// obligations only (harness §10.2). Optional obligations are recorded but never
/// block acceptance, and a mandatory failure is never offset by unrelated
/// supported obligations (core rule 6: never average away a mandatory failure).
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::obligation::{EvidenceRequirement, ObligationKind, ObligationOrigin};

    fn obl(mandatory: bool, min_confidence: Option<f64>) -> Obligation {
        Obligation {
            id: "o".into(),
            claim: "c".into(),
            kind: ObligationKind::Outcome,
            mandatory,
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
        }
    }

    fn view(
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

    #[test]
    fn fresh_pass_full_coverage_is_supported() {
        let s = obligation_state(
            &obl(true, None),
            &[view(true, Observation::Pass, true, None)],
        );
        assert_eq!(s, ObligationState::Supported);
    }

    #[test]
    fn fresh_fail_is_contradicted() {
        let s = obligation_state(
            &obl(true, None),
            &[view(true, Observation::Fail, true, None)],
        );
        assert_eq!(s, ObligationState::Contradicted);
    }

    #[test]
    fn absent_evidence_is_unknown() {
        assert_eq!(
            obligation_state(&obl(true, None), &[]),
            ObligationState::Unknown
        );
    }

    #[test]
    fn stale_evidence_is_unknown() {
        let s = obligation_state(
            &obl(true, None),
            &[view(false, Observation::Pass, true, None)],
        );
        assert_eq!(s, ObligationState::Unknown);
    }

    #[test]
    fn error_or_skip_is_unknown() {
        for r in [Observation::Error, Observation::Skip] {
            let s = obligation_state(&obl(true, None), &[view(true, r, true, None)]);
            assert_eq!(s, ObligationState::Unknown);
        }
    }

    #[test]
    fn partial_coverage_is_inconclusive() {
        let s = obligation_state(
            &obl(true, None),
            &[view(true, Observation::Pass, false, None)],
        );
        assert_eq!(s, ObligationState::Inconclusive);
    }

    #[test]
    fn contradictory_fresh_evidence_is_inconclusive() {
        // A fresh pass and a fresh blocked view disagree without a clean
        // falsifier: both are retained, the claim is not resolved.
        let s = obligation_state(
            &obl(true, None),
            &[
                view(true, Observation::Pass, true, None),
                view(true, Observation::Error, true, None),
            ],
        );
        assert_eq!(s, ObligationState::Inconclusive);
    }

    #[test]
    fn confidence_below_threshold_is_inconclusive() {
        let s = obligation_state(
            &obl(true, Some(0.9)),
            &[view(true, Observation::Pass, true, Some(0.5))],
        );
        assert_eq!(s, ObligationState::Inconclusive);
    }

    #[test]
    fn gate_rejects_on_contradicted_and_never_offsets() {
        let out = [
            ObligationOutcome {
                mandatory: true,
                state: ObligationState::Supported,
            },
            ObligationOutcome {
                mandatory: true,
                state: ObligationState::Contradicted,
            },
            ObligationOutcome {
                mandatory: true,
                state: ObligationState::Supported,
            },
        ];
        assert_eq!(compose(&out), Decision::Reject);
    }

    #[test]
    fn gate_gathers_on_unknown_or_inconclusive() {
        let out = [ObligationOutcome {
            mandatory: true,
            state: ObligationState::Unknown,
        }];
        assert_eq!(compose(&out), Decision::GatherEvidence);
        let out = [ObligationOutcome {
            mandatory: true,
            state: ObligationState::Inconclusive,
        }];
        assert_eq!(compose(&out), Decision::GatherEvidence);
    }

    #[test]
    fn gate_accepts_all_mandatory_supported_optional_ignored() {
        let out = [
            ObligationOutcome {
                mandatory: true,
                state: ObligationState::Supported,
            },
            ObligationOutcome {
                mandatory: false,
                state: ObligationState::Contradicted,
            },
        ];
        assert_eq!(compose(&out), Decision::Accept);
    }
}
