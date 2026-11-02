//! Plan §4.3 c8: the four-state obligation rules over
//! `oss_verdict_schema::verdict::obligation_state`. Pure. These pin the oracle
//! §2.2: unknown = nothing valid to weigh; inconclusive = observations exist but
//! are insufficient, partial or contradictory.
use oss_verdict_schema::obligation::{
    EvidenceRequirement, Obligation, ObligationKind, ObligationOrigin,
};
use oss_verdict_schema::verdict::{obligation_state, EvidenceView, ObligationState, Observation};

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
    }
}

fn view(fresh: bool, result: Observation, complete: bool, confidence: Option<f64>) -> EvidenceView {
    EvidenceView {
        fresh,
        result,
        complete,
        confidence,
    }
}

#[test]
fn fresh_pass_full_coverage_is_supported() {
    assert_eq!(
        obligation_state(&obl(None), &[view(true, Observation::Pass, true, None)]),
        ObligationState::Supported
    );
}

#[test]
fn fresh_fail_is_contradicted() {
    assert_eq!(
        obligation_state(&obl(None), &[view(true, Observation::Fail, true, None)]),
        ObligationState::Contradicted
    );
}

#[test]
fn absent_evidence_is_unknown() {
    // A mandatory obligation with no Evidence row at all: nothing to weigh.
    assert_eq!(obligation_state(&obl(None), &[]), ObligationState::Unknown);
}

#[test]
fn stale_evidence_is_unknown() {
    // Evidence whose artifact/environment mismatches the evaluated one is not
    // fresh; it is invalidated (§8.5) and cannot by itself establish anything.
    assert_eq!(
        obligation_state(&obl(None), &[view(false, Observation::Pass, true, None)]),
        ObligationState::Unknown
    );
}

#[test]
fn error_or_skip_is_unknown() {
    // A could-not-observe result (tool/environment/permission unavailable) is a
    // blocked observation: there is nothing valid to weigh.
    for r in [Observation::Error, Observation::Skip] {
        assert_eq!(
            obligation_state(&obl(None), &[view(true, r, true, None)]),
            ObligationState::Unknown
        );
    }
}

#[test]
fn partial_coverage_is_inconclusive() {
    // A fresh pass that did not reach the required coverage resolves nothing.
    assert_eq!(
        obligation_state(&obl(None), &[view(true, Observation::Pass, false, None)]),
        ObligationState::Inconclusive
    );
}

#[test]
fn contradictory_fresh_evidence_is_inconclusive() {
    // Two fresh views that disagree without a clean falsifier (a pass and a
    // blocked observation) are both retained, not averaged; the claim is
    // unresolved.
    assert_eq!(
        obligation_state(
            &obl(None),
            &[
                view(true, Observation::Pass, true, None),
                view(true, Observation::Error, true, None),
            ],
        ),
        ObligationState::Inconclusive
    );
}

#[test]
fn confidence_below_threshold_is_inconclusive() {
    // A fresh pass below the obligation's `min_confidence` is inconclusive, not
    // supported.
    assert_eq!(
        obligation_state(
            &obl(Some(0.9)),
            &[view(true, Observation::Pass, true, Some(0.5))]
        ),
        ObligationState::Inconclusive
    );
}
