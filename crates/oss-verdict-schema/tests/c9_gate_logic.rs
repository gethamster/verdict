//! Mirrors frozen contract intent c9 (plan §4.3): composition of obligation
//! states into a delivery decision via `oss_verdict_schema::verdict::compose`.
//! The `accepted_scope` binding is exercised end-to-end against the verdict
//! endpoint in the server crate's c9/c10 mirror; here the pure gate is pinned.
use oss_verdict_schema::verdict::{compose, Decision, ObligationOutcome, ObligationState};

fn m(state: ObligationState) -> ObligationOutcome {
    ObligationOutcome {
        mandatory: true,
        state,
    }
}
fn opt(state: ObligationState) -> ObligationOutcome {
    ObligationOutcome {
        mandatory: false,
        state,
    }
}

#[test]
fn any_mandatory_contradicted_rejects() {
    assert_eq!(
        compose(&[
            m(ObligationState::Supported),
            m(ObligationState::Contradicted)
        ]),
        Decision::Reject
    );
}

#[test]
fn any_mandatory_unknown_or_inconclusive_gathers() {
    assert_eq!(
        compose(&[m(ObligationState::Supported), m(ObligationState::Unknown)]),
        Decision::GatherEvidence
    );
    assert_eq!(
        compose(&[m(ObligationState::Inconclusive)]),
        Decision::GatherEvidence
    );
}

#[test]
fn all_mandatory_supported_accepts() {
    assert_eq!(
        compose(&[m(ObligationState::Supported), m(ObligationState::Supported)]),
        Decision::Accept
    );
}

#[test]
fn optional_obligation_unsupported_still_accepts() {
    // A non-mandatory obligation in any state never blocks acceptance.
    for s in [
        ObligationState::Contradicted,
        ObligationState::Unknown,
        ObligationState::Inconclusive,
    ] {
        assert_eq!(
            compose(&[m(ObligationState::Supported), opt(s)]),
            Decision::Accept
        );
    }
}

#[test]
fn mandatory_failure_not_offset() {
    // One contradicted mandatory obligation among many supported ones still
    // rejects (never averaged).
    let mut outcomes = vec![m(ObligationState::Supported); 5];
    outcomes.push(m(ObligationState::Contradicted));
    assert_eq!(compose(&outcomes), Decision::Reject);
}
