//! In-memory store for tests. Can be switched "down" to simulate outages.

use crate::{
    next_revision, AttemptTally, AttemptWork, ChangeVerdict, ContractKey, DecisionFilter,
    EvidenceFilter, IdemClaim, NewArtifact, NewAttempt, NewContract, NewEvidence, NewOutcome,
    NewRun, NewVerdict, ObservedAccept, ObservedAccepts, OutcomeLabel, OutcomeSource, Store,
    StoreError, StoredArtifact, StoredAttempt, StoredContract, StoredEvidence, StoredOutcome,
    StoredRun, StoredVerdict, TraceAccept,
};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// (scope, key) -> (request_hash, final status once completed, claimed at)
type IdemMap = HashMap<(String, String), (String, Option<u16>, Instant)>;

/// How long an uncompleted claim blocks its key before it can be reclaimed.
const IDEM_LEASE: Duration = Duration::from_secs(300);

#[derive(Default)]
pub struct MemStore {
    down: AtomicBool,
    contracts: Mutex<Vec<StoredContract>>,
    attempts: Mutex<Vec<StoredAttempt>>,
    artifacts: Mutex<Vec<StoredArtifact>>,
    evidence: Mutex<Vec<StoredEvidence>>,
    verdicts: Mutex<Vec<StoredVerdict>>,
    outcomes: Mutex<Vec<StoredOutcome>>,
    /// For each verdict a run issued, `(tenant_id, attempt id, verdict id)`.
    run_verdicts: Mutex<Vec<(String, String, i64)>>,
    idem: Mutex<IdemMap>,
}

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
    }
    fn up(&self) -> Result<(), StoreError> {
        if self.down.load(Ordering::SeqCst) {
            Err(StoreError::Unavailable("mem store is down".into()))
        } else {
            Ok(())
        }
    }
}

fn conflict(why: &str) -> StoreError {
    StoreError::Conflict(why.into())
}

fn contract_in_org(contracts: &[StoredContract], id: i64, tenant_id: &str) -> bool {
    contracts
        .iter()
        .any(|s| s.id == id && s.contract.key.tenant == tenant_id)
}

// The rules the databases enforce with keys and CHECK constraints. Each
// takes the records it reads, so a caller holding their locks can check
// several records before storing any. Locks are always taken in the order
// contracts, attempts, artifacts, evidence, verdicts.

fn check_attempt(
    contracts: &[StoredContract],
    attempts: &[StoredAttempt],
    a: &NewAttempt,
) -> Result<(), StoreError> {
    if !contract_in_org(contracts, a.contract_id, &a.tenant_id) {
        return Err(conflict(
            "attempt references a contract outside its organization",
        ));
    }
    // The attempt id is unique only within an organization (PK is
    // (tenant_id, id)); two organizations may reuse the same id.
    if attempts
        .iter()
        .any(|s| s.attempt.id == a.id && s.attempt.tenant_id == a.tenant_id)
    {
        return Err(conflict("attempt id exists"));
    }
    Ok(())
}

/// Mirrors the foreign keys: the contract, attempt and artifact must all
/// belong to the evidence's organization, and the attempt must belong to
/// the evidence's contract. Check runs are not held in memory, so any
/// `check_run_id` is an unknown reference here.
fn check_evidence(
    contracts: &[StoredContract],
    attempts: &[StoredAttempt],
    artifacts: &[StoredArtifact],
    e: &NewEvidence,
) -> Result<(), StoreError> {
    e.validate().map_err(conflict)?;
    if !contract_in_org(contracts, e.contract_id, &e.tenant_id) {
        return Err(conflict(
            "evidence references a contract outside its organization",
        ));
    }
    if !attempts.iter().any(|s| {
        s.attempt.id == e.attempt_id
            && s.attempt.tenant_id == e.tenant_id
            && s.attempt.contract_id == e.contract_id
    }) {
        return Err(conflict(
            "evidence references an attempt outside its organization or contract",
        ));
    }
    if !has_artifact(artifacts, &e.tenant_id, &e.artifact_digest) {
        return Err(conflict(
            "evidence references an artifact outside its organization",
        ));
    }
    if e.check_run_id.is_some() {
        return Err(conflict("unknown check run"));
    }
    Ok(())
}

/// The digest is unique only within an organization (PK is
/// (tenant_id, artifact_digest)); the same digest registered by another
/// organization is a separate artifact.
fn has_artifact(artifacts: &[StoredArtifact], tenant_id: &str, digest: &str) -> bool {
    artifacts
        .iter()
        .any(|s| s.artifact.artifact_digest == digest && s.artifact.tenant_id == tenant_id)
}

fn check_verdict(contracts: &[StoredContract], v: &NewVerdict) -> Result<(), StoreError> {
    if !contract_in_org(contracts, v.contract_id, &v.tenant_id) {
        return Err(conflict(
            "verdict references a contract outside its organization",
        ));
    }
    if v.environment_id.is_empty() {
        return Err(conflict(
            "a verdict must name the environment it was judged in",
        ));
    }
    let decisions = [
        "accept",
        "reject",
        "gather_evidence",
        "needs_clarification",
        "blocked",
    ];
    let states = ["supported", "contradicted", "unknown", "inconclusive"];
    if !decisions.contains(&v.decision.as_str())
        || v.obligations
            .iter()
            .any(|o| !states.contains(&o.state.as_str()))
        || v.accepted() != v.accepted_scope.is_some()
    {
        return Err(conflict(
            "a verdict needs a known decision and states, and a scope exactly on accept",
        ));
    }
    Ok(())
}

/// Whether two verdicts judge the same contract, artifact and environment
/// with the same evaluator: revisions of one another.
fn same_key(a: &NewVerdict, b: &NewVerdict) -> bool {
    a.contract_id == b.contract_id
        && a.contract_version == b.contract_version
        && a.artifact_digest == b.artifact_digest
        && a.environment_id == b.environment_id
        && a.evaluator_version == b.evaluator_version
}

/// The newest verdict for `v`'s key, as `(id, revision)`.
fn newest_revision(verdicts: &[StoredVerdict], v: &NewVerdict) -> Option<(i64, i32)> {
    verdicts
        .iter()
        .filter(|s| same_key(&s.verdict, v))
        .max_by_key(|s| s.revision)
        .map(|s| (s.id, s.revision))
}

/// Whether `v` is the verdict that counts for its key: none of `verdicts`
/// is a later revision of it.
fn counts(verdicts: &[StoredVerdict], v: &StoredVerdict) -> bool {
    !verdicts
        .iter()
        .any(|s| same_key(&s.verdict, &v.verdict) && s.revision > v.revision)
}

#[async_trait]
impl Store for MemStore {
    async fn change_verdicts(&self, binding: &ChangeVerdict) -> Result<Vec<i64>, StoreError> {
        self.up()?;
        let attempts = self.attempts.lock().expect("lock");
        let links = self.run_verdicts.lock().expect("lock");
        Ok(links
            .iter()
            .filter_map(|(tenant, attempt_id, verdict_id)| {
                if tenant != &binding.tenant_id {
                    return None;
                }
                let attempt = attempts
                    .iter()
                    .find(|a| a.attempt.tenant_id == *tenant && a.attempt.id == *attempt_id)?;
                let change = attempt
                    .attempt
                    .generation_settings
                    .as_ref()?
                    .get("_oss_verdict_change")?;
                (change["project"] == binding.project_id
                    && change["thread"] == binding.thread_id
                    && change["repository"] == binding.repository_id
                    && change["head"] == binding.head_sha)
                    .then_some(*verdict_id)
            })
            .collect())
    }
    async fn ping(&self) -> Result<(), StoreError> {
        self.up()
    }
    async fn migration_version(&self) -> Result<Option<i64>, StoreError> {
        self.up()?;
        Ok(Some(9))
    }

    async fn insert_contract_with_obligations(
        &self,
        c: NewContract,
        obligations: serde_json::Value,
    ) -> Result<StoredContract, StoreError> {
        self.up()?;
        let mut all = self.contracts.lock().expect("lock");
        if all.iter().any(|s| s.contract.key == c.key) {
            return Err(StoreError::Conflict("contract version exists".into()));
        }
        let s = StoredContract {
            id: all.len() as i64 + 1,
            contract: c,
            obligations,
            frozen_at: chrono::Utc::now(),
        };
        all.push(s.clone());
        Ok(s)
    }
    async fn get_contract(&self, k: &ContractKey) -> Result<Option<StoredContract>, StoreError> {
        self.up()?;
        let all = self.contracts.lock().expect("lock");
        Ok(all.iter().find(|s| &s.contract.key == k).cloned())
    }
    async fn get_contract_by_id(
        &self,
        tenant_id: &str,
        id: i64,
    ) -> Result<Option<StoredContract>, StoreError> {
        self.up()?;
        let all = self.contracts.lock().expect("lock");
        Ok(all
            .iter()
            .find(|s| s.id == id && s.contract.key.tenant == tenant_id)
            .cloned())
    }

    async fn insert_attempt_with(
        &self,
        a: NewAttempt,
        work: AttemptWork,
    ) -> Result<StoredAttempt, StoreError> {
        self.up()?;
        let contracts = self.contracts.lock().expect("lock");
        let mut all = self.attempts.lock().expect("lock");
        check_attempt(&contracts, &all, &a)?;
        work.validate().map_err(|m| StoreError::Refused(m.into()))?;
        let s = StoredAttempt {
            attempt: a,
            work,
            started_at: chrono::Utc::now(),
        };
        all.push(s.clone());
        Ok(s)
    }
    async fn attempt_tallies(
        &self,
        tenant_id: &str,
        since: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<AttemptTally>, StoreError> {
        self.up()?;
        let attempts = self.attempts.lock().expect("lock");
        let verdicts = self.verdicts.lock().expect("lock");
        let outcomes = self.outcomes.lock().expect("lock");
        let run_verdicts = self.run_verdicts.lock().expect("lock");
        Ok(attempts
            .iter()
            .filter(|s| s.attempt.tenant_id == tenant_id && s.started_at >= since)
            .map(|s| {
                let verdict = run_verdicts
                    .iter()
                    .find(|(t, a, _)| *t == s.attempt.tenant_id && *a == s.attempt.id)
                    .and_then(|(_, _, id)| verdicts.iter().find(|v| v.id == *id));
                AttemptTally {
                    model: s.attempt.model_version.clone(),
                    harness: s.attempt.toolset_version.clone(),
                    work: s.work.clone(),
                    decision: verdict.map(|v| v.verdict.decision.clone()),
                    boomerang: verdict.is_some_and(|v| {
                        outcomes.iter().any(|o| {
                            o.outcome.verdict_id == v.id
                                && o.outcome.tenant_id == tenant_id
                                && o.outcome.label == OutcomeLabel::Boomerang
                        })
                    }),
                }
            })
            .collect())
    }

    async fn get_attempt(
        &self,
        tenant_id: &str,
        id: &str,
    ) -> Result<Option<StoredAttempt>, StoreError> {
        self.up()?;
        let all = self.attempts.lock().expect("lock");
        Ok(all
            .iter()
            .find(|s| s.attempt.id == id && s.attempt.tenant_id == tenant_id)
            .cloned())
    }

    async fn insert_artifact(&self, a: NewArtifact) -> Result<StoredArtifact, StoreError> {
        self.up()?;
        let mut all = self.artifacts.lock().expect("lock");
        if has_artifact(&all, &a.tenant_id, &a.artifact_digest) {
            return Err(conflict("artifact digest exists"));
        }
        let s = StoredArtifact {
            artifact: a,
            recorded_at: chrono::Utc::now(),
        };
        all.push(s.clone());
        Ok(s)
    }

    async fn insert_evidence(&self, e: NewEvidence) -> Result<StoredEvidence, StoreError> {
        self.up()?;
        let contracts = self.contracts.lock().expect("lock");
        let attempts = self.attempts.lock().expect("lock");
        let artifacts = self.artifacts.lock().expect("lock");
        let mut all = self.evidence.lock().expect("lock");
        check_evidence(&contracts, &attempts, &artifacts, &e)?;
        let s = StoredEvidence {
            id: all.len() as i64 + 1,
            evidence: e,
            collected_at: chrono::Utc::now(),
        };
        all.push(s.clone());
        Ok(s)
    }
    async fn attach_evidence(
        &self,
        a: NewArtifact,
        e: NewEvidence,
    ) -> Result<StoredEvidence, StoreError> {
        let added = match self.insert_artifact(a.clone()).await {
            Ok(_) => true,
            Err(StoreError::Conflict(_)) => false, // already registered: keep it
            Err(err) => return Err(err),
        };
        let res = self.insert_evidence(e).await;
        if res.is_err() && added {
            // Roll back, as the Postgres transaction would.
            self.artifacts.lock().expect("lock").retain(|s| {
                !(s.artifact.tenant_id == a.tenant_id
                    && s.artifact.artifact_digest == a.artifact_digest)
            });
        }
        res
    }
    async fn query_evidence(&self, f: &EvidenceFilter) -> Result<Vec<StoredEvidence>, StoreError> {
        self.up()?;
        let all = self.evidence.lock().expect("lock");
        Ok(all
            .iter()
            .filter(|s| {
                s.evidence.tenant_id == f.tenant_id && s.evidence.contract_id == f.contract_id
            })
            .filter(|s| {
                f.obligation_id
                    .as_ref()
                    .is_none_or(|o| &s.evidence.obligation_id == o)
            })
            .filter(|s| {
                f.artifact_digest
                    .as_ref()
                    .is_none_or(|a| &s.evidence.artifact_digest == a)
            })
            .cloned()
            .collect())
    }

    async fn latest_evidence_per_procedure(
        &self,
        tenant_id: &str,
        contract_id: i64,
        environment_id: Option<&str>,
    ) -> Result<Vec<StoredEvidence>, StoreError> {
        self.up()?;
        let all = self.evidence.lock().expect("lock");
        // Ids rise in insertion order, so a later piece replaces an earlier.
        let mut latest: HashMap<&str, &StoredEvidence> = HashMap::new();
        for s in all.iter() {
            if s.evidence.tenant_id != tenant_id || s.evidence.contract_id != contract_id {
                continue;
            }
            if environment_id.is_some() && s.evidence.environment_id.as_deref() != environment_id {
                continue;
            }
            if let Some(procedure) = &s.evidence.procedure_id {
                latest.insert(procedure, s);
            }
        }
        let mut latest: Vec<StoredEvidence> = latest.into_values().cloned().collect();
        latest.sort_by_key(|s| s.id);
        Ok(latest)
    }

    async fn record_run(&self, run: NewRun) -> Result<StoredRun, StoreError> {
        self.up()?;
        // Every lock is held throughout, so nothing else is stored in
        // between and what a refused run added can be taken back.
        let contracts = self.contracts.lock().expect("lock");
        let mut attempts = self.attempts.lock().expect("lock");
        let mut artifacts = self.artifacts.lock().expect("lock");
        let mut evidence = self.evidence.lock().expect("lock");
        let mut verdicts = self.verdicts.lock().expect("lock");
        let first_id = evidence.len() as i64 + 1;
        let ids: Vec<i64> = (first_id..).take(run.evidence.len()).collect();
        let verdict = run.verdict_citing(&ids)?;
        check_verdict(&contracts, &verdict)?;
        let revision = next_revision(newest_revision(&verdicts, &verdict), run.redo.as_ref())?;
        check_attempt(&contracts, &attempts, &run.attempt)?;
        run.work
            .validate()
            .map_err(|m| StoreError::Refused(m.into()))?;
        let now = chrono::Utc::now();
        let (had_attempts, had_artifacts) = (attempts.len(), artifacts.len());
        let attempt = StoredAttempt {
            attempt: run.attempt,
            work: run.work,
            started_at: now,
        };
        attempts.push(attempt.clone());
        let a = run.artifact;
        if !has_artifact(&artifacts, &a.tenant_id, &a.artifact_digest) {
            artifacts.push(StoredArtifact {
                artifact: a,
                recorded_at: now,
            });
        }
        if let Err(refused) = run
            .evidence
            .iter()
            .try_for_each(|e| check_evidence(&contracts, &attempts, &artifacts, e))
        {
            attempts.truncate(had_attempts);
            artifacts.truncate(had_artifacts);
            return Err(refused);
        }
        let stored: Vec<StoredEvidence> = run
            .evidence
            .into_iter()
            .zip(ids)
            .map(|(e, id)| StoredEvidence {
                id,
                evidence: e,
                collected_at: now,
            })
            .collect();
        evidence.extend(stored.iter().cloned());
        let (revises, redo_reason) = match run.redo {
            Some(redo) => (Some(redo.revises), Some(redo.reason)),
            None => (None, None),
        };
        let verdict = StoredVerdict {
            id: verdicts.len() as i64 + 1,
            verdict,
            issued_at: now,
            revision,
            revises,
            redo_reason,
        };
        verdicts.push(verdict.clone());
        self.run_verdicts.lock().expect("lock").push((
            attempt.attempt.tenant_id.clone(),
            attempt.attempt.id.clone(),
            verdict.id,
        ));
        Ok(StoredRun {
            attempt,
            evidence: stored,
            verdict,
        })
    }

    async fn insert_verdict(&self, v: NewVerdict) -> Result<StoredVerdict, StoreError> {
        self.up()?;
        let contracts = self.contracts.lock().expect("lock");
        let mut all = self.verdicts.lock().expect("lock");
        check_verdict(&contracts, &v)?;
        let revision = next_revision(newest_revision(&all, &v), None)?;
        let s = StoredVerdict {
            id: all.len() as i64 + 1,
            verdict: v,
            issued_at: chrono::Utc::now(),
            revision,
            revises: None,
            redo_reason: None,
        };
        all.push(s.clone());
        Ok(s)
    }
    async fn get_verdict(
        &self,
        key: &ContractKey,
        artifact_digest: &str,
        environment_id: &str,
        evaluator_version: &str,
    ) -> Result<Option<StoredVerdict>, StoreError> {
        self.up()?;
        let Some(contract_id) = self
            .contracts
            .lock()
            .expect("lock")
            .iter()
            .find(|s| &s.contract.key == key)
            .map(|s| s.id)
        else {
            return Ok(None);
        };
        let all = self.verdicts.lock().expect("lock");
        Ok(all
            .iter()
            .filter(|s| {
                s.verdict.contract_id == contract_id
                    && s.verdict.artifact_digest == artifact_digest
                    && s.verdict.environment_id == environment_id
                    && s.verdict.evaluator_version == evaluator_version
            })
            .max_by_key(|s| s.revision)
            .cloned())
    }

    async fn verdicts_for_decision(
        &self,
        f: &DecisionFilter,
    ) -> Result<Vec<StoredVerdict>, StoreError> {
        self.up()?;
        let citing: std::collections::HashSet<i64> = self
            .contracts
            .lock()
            .expect("lock")
            .iter()
            .filter(|c| c.contract.key.tenant == f.tenant_id)
            .filter(|c| !c.obligations_citing(&f.decision_ref).is_empty())
            .map(|c| c.id)
            .collect();
        // Ids are assigned in insertion order, so reversed is newest first.
        Ok(self
            .verdicts
            .lock()
            .expect("lock")
            .iter()
            .rev()
            .filter(|v| f.before.is_none_or(|b| v.id < b))
            .filter(|v| {
                v.verdict.tenant_id == f.tenant_id && citing.contains(&v.verdict.contract_id)
            })
            .take(f.limit as usize)
            .cloned()
            .collect())
    }

    async fn get_verdict_by_id(
        &self,
        tenant_id: &str,
        id: i64,
    ) -> Result<Option<StoredVerdict>, StoreError> {
        self.up()?;
        Ok(self
            .verdicts
            .lock()
            .expect("lock")
            .iter()
            .find(|v| v.id == id && v.verdict.tenant_id == tenant_id)
            .cloned())
    }

    async fn insert_outcome(&self, o: NewOutcome) -> Result<StoredOutcome, StoreError> {
        self.up()?;
        if (o.source == OutcomeSource::Trace) != o.trace_event_id.is_some() {
            return Err(StoreError::Conflict(
                "a trace outcome, and only one, names its trace event".into(),
            ));
        }
        let accepted = self.verdicts.lock().expect("lock").iter().any(|v| {
            v.id == o.verdict_id && v.verdict.tenant_id == o.tenant_id && v.verdict.accepted()
        });
        if !accepted {
            return Err(StoreError::Conflict(
                "outcome references no accepted verdict in its organization".into(),
            ));
        }
        let mut all = self.outcomes.lock().expect("lock");
        if let Some(ev) = &o.trace_event_id {
            if all
                .iter()
                .any(|s| s.outcome.trace_event_id.as_ref() == Some(ev))
            {
                return Err(StoreError::Conflict("trace event already recorded".into()));
            }
        }
        let s = StoredOutcome {
            id: all.len() as i64 + 1,
            outcome: o,
            recorded_at: chrono::Utc::now(),
        };
        all.push(s.clone());
        Ok(s)
    }

    async fn declare_repair(
        &self,
        mut o: NewOutcome,
        correction: i64,
    ) -> Result<StoredOutcome, StoreError> {
        self.up()?;
        crate::prepare_repair(&mut o, correction)?;
        // Match record_run's lock order. Neither verdict can be replaced
        // between this check and the append.
        let contracts = self.contracts.lock().expect("lock");
        let verdicts = self.verdicts.lock().expect("lock");
        let target = |id| {
            let v = verdicts.iter().find(|v| {
                v.id == id && v.verdict.tenant_id == o.tenant_id && v.verdict.accepted()
            })?;
            let contract = contracts.iter().find(|c| c.id == v.verdict.contract_id)?;
            Some((&contract.contract.key.project, v))
        };
        let (original, repair) = match (target(o.verdict_id), target(correction)) {
            (Some((a, x)), Some((b, y)))
                if a == b && x.verdict.artifact_digest != y.verdict.artifact_digest =>
            {
                (x, y)
            }
            _ => return Err(StoreError::Conflict(crate::INVALID_REPAIR.into())),
        };
        let mut all = self.outcomes.lock().expect("lock");
        if let Some(row) = all.iter().find(|row| row.outcome.same_repair(&o)) {
            return row.clone().replay_repair(&o);
        }
        if !counts(&verdicts, original) || !counts(&verdicts, repair) {
            return Err(StoreError::Conflict(crate::INVALID_REPAIR.into()));
        }
        let row = StoredOutcome {
            id: all.len() as i64 + 1,
            outcome: o,
            recorded_at: chrono::Utc::now(),
        };
        all.push(row.clone());
        Ok(row)
    }

    async fn correction_history(
        &self,
        tenant: &str,
    ) -> Result<crate::CorrectionHistory, StoreError> {
        self.up()?;
        let mut history = crate::CorrectionHistory::default();
        let mut ids = std::collections::HashSet::new();
        let all = self.outcomes.lock().expect("lock");
        for row in all
            .iter()
            .map(|s| &s.outcome)
            .filter(|o| o.tenant_id == tenant && o.label == OutcomeLabel::Boomerang)
        {
            ids.insert(row.verdict_id);
            history.reports += 1;
            match row.source {
                OutcomeSource::Manual => history.manual += 1,
                OutcomeSource::Trace => history.trace += 1,
            }
        }
        history.corrected_acceptances = ids.len() as i64;
        Ok(history)
    }

    async fn outcomes_for_verdict(
        &self,
        tenant_id: &str,
        verdict_id: i64,
    ) -> Result<Vec<StoredOutcome>, StoreError> {
        self.up()?;
        Ok(self
            .outcomes
            .lock()
            .expect("lock")
            .iter()
            .filter(|s| s.outcome.tenant_id == tenant_id && s.outcome.verdict_id == verdict_id)
            .cloned()
            .collect())
    }

    async fn observed_accepts(
        &self,
        tenant_id: &str,
        observed_before: chrono::DateTime<chrono::Utc>,
        limit: u32,
    ) -> Result<ObservedAccepts, StoreError> {
        self.up()?;
        let mut outcomes: HashMap<i64, Vec<_>> = HashMap::new();
        for o in self
            .outcomes
            .lock()
            .expect("lock")
            .iter()
            .filter(|o| o.outcome.tenant_id == tenant_id)
        {
            outcomes
                .entry(o.outcome.verdict_id)
                .or_default()
                .push((o.outcome.label, o.recorded_at));
        }
        let mut work: HashMap<(i64, String), ObservedAccept> = HashMap::new();
        let verdicts = self.verdicts.lock().expect("lock");
        for v in verdicts.iter() {
            if v.verdict.tenant_id != tenant_id || !v.verdict.accepted() || !counts(&verdicts, v) {
                continue;
            }
            let a = work
                .entry((v.verdict.contract_id, v.verdict.artifact_digest.clone()))
                .or_insert(ObservedAccept {
                    first_at: v.issued_at,
                    first_verdict_id: v.id,
                    boomerang_verdict_id: None,
                    corrected_at: None,
                    clean_at: None,
                });
            a.first_at = a.first_at.min(v.issued_at);
            a.first_verdict_id = a.first_verdict_id.min(v.id);
            for &(label, at) in outcomes.get(&v.id).into_iter().flatten() {
                match label {
                    OutcomeLabel::Boomerang => {
                        a.boomerang_verdict_id =
                            Some(v.id.min(a.boomerang_verdict_id.unwrap_or(v.id)));
                        a.corrected_at = Some(at.min(a.corrected_at.unwrap_or(at)));
                    }
                    OutcomeLabel::Clean => a.clean_at = Some(at.max(a.clean_at.unwrap_or(at))),
                }
            }
        }
        let mut work: Vec<_> = work.into_values().collect();
        work.sort_by_key(|a| std::cmp::Reverse((a.first_at, a.first_verdict_id)));
        let mut out = ObservedAccepts::default();
        for a in work {
            if out.latest.len() < limit as usize {
                out.latest.push(a);
            }
            if a.first_at > observed_before {
                out.pending += 1;
                out.came_back += i64::from(a.boomerang_verdict_id.is_some());
            } else if out.accepts.len() < limit as usize {
                out.accepts.push(a);
            }
        }
        Ok(out)
    }

    async fn accepts_from_trace_thread(
        &self,
        thread: &str,
        at: chrono::DateTime<chrono::Utc>,
        limit: u32,
    ) -> Result<Vec<TraceAccept>, StoreError> {
        self.up()?;
        // An attempt whose thread is its contract's own is not on a trace thread.
        let contract_threads: HashMap<(String, i64), String> = self
            .contracts
            .lock()
            .expect("lock")
            .iter()
            .map(|c| {
                (
                    (c.contract.key.tenant.clone(), c.id),
                    c.contract.key.thread.clone(),
                )
            })
            .collect();
        let on_thread: std::collections::HashSet<(String, String)> = self
            .attempts
            .lock()
            .expect("lock")
            .iter()
            .filter(|a| a.attempt.thread_id == thread)
            .filter(|a| {
                contract_threads.get(&(a.attempt.tenant_id.clone(), a.attempt.contract_id))
                    != Some(&a.attempt.thread_id)
            })
            .map(|a| (a.attempt.tenant_id.clone(), a.attempt.id.clone()))
            .collect();
        // The (organization, contract, files) those attempts gave evidence for.
        let work: std::collections::HashSet<(String, i64, String)> = self
            .evidence
            .lock()
            .expect("lock")
            .iter()
            .filter(|e| {
                on_thread.contains(&(e.evidence.tenant_id.clone(), e.evidence.attempt_id.clone()))
            })
            .map(|e| {
                (
                    e.evidence.tenant_id.clone(),
                    e.evidence.contract_id,
                    e.evidence.artifact_digest.clone(),
                )
            })
            .collect();
        let mut found: Vec<&StoredVerdict> = Vec::new();
        let verdicts = self.verdicts.lock().expect("lock");
        found.extend(verdicts.iter().filter(|v| {
            v.verdict.accepted()
                && v.issued_at <= at
                && counts(&verdicts, v)
                && work.contains(&(
                    v.verdict.tenant_id.clone(),
                    v.verdict.contract_id,
                    v.verdict.artifact_digest.clone(),
                ))
        }));
        found.sort_by(|a, b| (b.issued_at, b.id).cmp(&(a.issued_at, a.id)));
        // The newest per organization.
        let mut seen = std::collections::HashSet::new();
        Ok(found
            .into_iter()
            .filter(|v| seen.insert(v.verdict.tenant_id.clone()))
            .take(limit as usize)
            .map(|v| TraceAccept {
                tenant_id: v.verdict.tenant_id.clone(),
                verdict_id: v.id,
            })
            .collect())
    }

    async fn idem_claim(&self, s: &str, k: &str, h: &str) -> Result<IdemClaim, StoreError> {
        self.up()?;
        let mut m = self.idem.lock().expect("lock");
        let key = (s.to_owned(), k.to_owned());
        Ok(match m.get(&key) {
            Some((_, None, at)) if at.elapsed() >= IDEM_LEASE => {
                m.insert(key, (h.into(), None, Instant::now()));
                IdemClaim::New
            }
            None => {
                m.insert(key, (h.into(), None, Instant::now()));
                IdemClaim::New
            }
            Some((hash, ..)) if hash != h => IdemClaim::Mismatch,
            Some((_, None, _)) => IdemClaim::InProgress,
            Some((_, Some(st), _)) => IdemClaim::Replay { status: *st },
        })
    }
    async fn idem_complete(&self, s: &str, k: &str, st: u16) -> Result<(), StoreError> {
        self.up()?;
        match self
            .idem
            .lock()
            .expect("lock")
            .get_mut(&(s.into(), k.into()))
        {
            Some(e) => {
                e.1 = Some(st);
                Ok(())
            }
            None => Err(StoreError::Internal(
                "idempotency key vanished before completion".into(),
            )),
        }
    }
    async fn idem_release(&self, s: &str, k: &str) -> Result<(), StoreError> {
        self.up()?;
        let mut m = self.idem.lock().expect("lock");
        let key = (s.to_owned(), k.to_owned());
        if matches!(m.get(&key), Some((_, None, _))) {
            m.remove(&key);
        }
        Ok(())
    }
}
