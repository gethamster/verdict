//! Mirrors frozen contract intent c8 (plan §4.3): the four-state rules over
//! `oss_verdict_schema::verdict::obligation_state`.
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
    assert_eq!(obligation_state(&obl(None), &[]), ObligationState::Unknown);
}

#[test]
fn stale_evidence_is_unknown() {
    // artifact/environment mismatch -> not fresh -> invalidated.
    assert_eq!(
        obligation_state(&obl(None), &[view(false, Observation::Pass, true, None)]),
        ObligationState::Unknown
    );
}

#[test]
fn error_or_skip_is_unknown() {
    for r in [Observation::Error, Observation::Skip] {
        assert_eq!(
            obligation_state(&obl(None), &[view(true, r, true, None)]),
            ObligationState::Unknown
        );
    }
}

#[test]
fn partial_coverage_is_inconclusive() {
    assert_eq!(
        obligation_state(&obl(None), &[view(true, Observation::Pass, false, None)]),
        ObligationState::Inconclusive
    );
}

#[test]
fn contradictory_fresh_evidence_is_inconclusive() {
    let s = obligation_state(
        &obl(None),
        &[
            view(true, Observation::Pass, true, None),
            view(true, Observation::Error, true, None),
        ],
    );
    assert_eq!(s, ObligationState::Inconclusive);
}

#[test]
fn confidence_below_threshold_is_inconclusive() {
    assert_eq!(
        obligation_state(
            &obl(Some(0.9)),
            &[view(true, Observation::Pass, true, Some(0.5))]
        ),
        ObligationState::Inconclusive
    );
}
