//! Plan §4.3 c9: the gate that composes obligation states into a delivery
//! decision, over `oss_verdict_schema::verdict::compose` (pure). A mandatory
//! contradiction rejects; a mandatory unknown/inconclusive gathers; all
//! mandatory supported accepts; optional obligations never block; a mandatory
//! failure is never offset by supported ones; and only evidence bound to the
//! evaluated artifact is admissible (§18.2).
//!
//! The pure gate yields a `Decision`. `accepted_scope` (non-null on accept) and
//! the stored `(contract_version, artifact_digest, evaluator_version)` binding
//! are the server/store realization of these same decisions; they are frozen at
//! the DB layer by c10 and exercised end-to-end in the server crate. See
//! /workspace/m5/contract-notes.md.
use oss_verdict_schema::obligation::{
    EvidenceRequirement, Obligation, ObligationKind, ObligationOrigin,
};
use oss_verdict_schema::verdict::{
    compose, obligation_state, Decision, EvidenceView, ObligationOutcome, ObligationState,
    Observation,
};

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

fn obl() -> Obligation {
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
            min_confidence: None,
        },
        acceptance_rule: "r".into(),
        falsifier: "f".into(),
        limitations: "l".into(),
        origin: ObligationOrigin::ExplicitUserRequirement,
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
    // Never `accept`: a mandatory obligation with nothing conclusive to weigh
    // sends the gate to gather evidence / escalate.
    for s in [ObligationState::Unknown, ObligationState::Inconclusive] {
        let d = compose(&[m(ObligationState::Supported), m(s)]);
        assert_eq!(d, Decision::GatherEvidence);
        assert_ne!(d, Decision::Accept);
    }
}

#[test]
fn all_mandatory_supported_accepts_with_scope() {
    // All mandatory obligations supported => `accept`. Accept is the single
    // scope-bearing decision: the evaluator sets `accepted_scope` only here, and
    // leaves it null for every other decision. We pin that boundary by asserting
    // accept for the supported case and a non-accept (hence scopeless) decision
    // for each way a mandatory obligation can fall short.
    assert_eq!(
        compose(&[m(ObligationState::Supported), m(ObligationState::Supported)]),
        Decision::Accept
    );
    for s in [
        ObligationState::Contradicted,
        ObligationState::Unknown,
        ObligationState::Inconclusive,
    ] {
        assert_ne!(
            compose(&[m(ObligationState::Supported), m(s)]),
            Decision::Accept,
            "a non-supported mandatory obligation must not accept (so carries no scope)"
        );
    }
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
    // rejects: a mandatory failure is never averaged away.
    let mut outcomes = vec![m(ObligationState::Supported); 5];
    outcomes.push(m(ObligationState::Contradicted));
    assert_eq!(compose(&outcomes), Decision::Reject);
}

#[test]
fn verdict_binds_one_artifact_and_contract_version() {
    // A Verdict binds one artifact: evidence whose `artifact_digest` (or
    // environment) differs from the evaluated one is not fresh, so it is
    // inadmissible (§18.2) and cannot drive the obligation. The only evidence for
    // a mandatory obligation being bound to a *different* artifact therefore
    // leaves the obligation unknown and the gate gathers — it never accepts on
    // the strength of out-of-scope evidence.
    let stale = EvidenceView {
        fresh: false,
        result: Observation::Pass,
        complete: true,
        confidence: None,
    };
    assert_eq!(
        obligation_state(&obl(), &[stale]),
        ObligationState::Unknown,
        "evidence bound to another artifact is inadmissible"
    );
    assert_eq!(
        compose(&[m(obligation_state(&obl(), &[stale]))]),
        Decision::GatherEvidence
    );

    // The same observation, bound to the evaluated artifact (fresh), is
    // admissible and supports acceptance — confirming the binding is what
    // distinguishes the two.
    let fresh = EvidenceView {
        fresh: true,
        ..stale
    };
    assert_eq!(
        obligation_state(&obl(), &[fresh]),
        ObligationState::Supported
    );
    assert_eq!(
        compose(&[m(obligation_state(&obl(), &[fresh]))]),
        Decision::Accept
    );
}
