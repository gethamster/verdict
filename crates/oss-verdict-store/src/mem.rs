//! In-memory store for tests. Can be switched "down" to simulate outages.

use crate::{
    ContractKey, DecisionFilter, EvidenceFilter, IdemClaim, NewArtifact, NewAttempt, NewContract,
    NewEvidence, NewOutcome, NewVerdict, ObservedAccept, ObservedAccepts, OutcomeLabel,
    OutcomeSource, Store, StoreError, StoredArtifact, StoredAttempt, StoredContract,
    StoredEvidence, StoredOutcome, StoredVerdict, TraceAccept,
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
    idem: Mutex<IdemMap>,
}

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
    }
    fn contract_in_org(&self, id: i64, tenant_id: &str) -> bool {
        self.contracts
            .lock()
            .expect("lock")
            .iter()
            .any(|s| s.id == id && s.contract.key.tenant == tenant_id)
    }
    fn up(&self) -> Result<(), StoreError> {
        if self.down.load(Ordering::SeqCst) {
            Err(StoreError::Unavailable("mem store is down".into()))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl Store for MemStore {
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

    async fn insert_attempt(&self, a: NewAttempt) -> Result<StoredAttempt, StoreError> {
        self.up()?;
        if !self.contract_in_org(a.contract_id, &a.tenant_id) {
            return Err(StoreError::Conflict(
                "attempt references a contract outside its organization".into(),
            ));
        }
        let mut all = self.attempts.lock().expect("lock");
        // The attempt id is unique only within an organization (PK is
        // (tenant_id, id)); two organizations may reuse the same id.
        if all
            .iter()
            .any(|s| s.attempt.id == a.id && s.attempt.tenant_id == a.tenant_id)
        {
            return Err(StoreError::Conflict("attempt id exists".into()));
        }
        let s = StoredAttempt {
            attempt: a,
            started_at: chrono::Utc::now(),
        };
        all.push(s.clone());
        Ok(s)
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
        // The digest is unique only within an organization (PK is
        // (tenant_id, artifact_digest)); the same digest registered by another
        // organization is a separate artifact, not a conflict.
        if all.iter().any(|s| {
            s.artifact.artifact_digest == a.artifact_digest && s.artifact.tenant_id == a.tenant_id
        }) {
            return Err(StoreError::Conflict("artifact digest exists".into()));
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
        e.validate().map_err(|m| StoreError::Conflict(m.into()))?;
        // Mirror the foreign keys: the contract, attempt and artifact must all
        // belong to the evidence's organization, and the attempt must belong to
        // the evidence's contract. Check runs are not held in memory, so any
        // `check_run_id` is an unknown reference here.
        if !self.contract_in_org(e.contract_id, &e.tenant_id) {
            return Err(StoreError::Conflict(
                "evidence references a contract outside its organization".into(),
            ));
        }
        if !self.attempts.lock().expect("lock").iter().any(|s| {
            s.attempt.id == e.attempt_id
                && s.attempt.tenant_id == e.tenant_id
                && s.attempt.contract_id == e.contract_id
        }) {
            return Err(StoreError::Conflict(
                "evidence references an attempt outside its organization or contract".into(),
            ));
        }
        if !self.artifacts.lock().expect("lock").iter().any(|s| {
            s.artifact.artifact_digest == e.artifact_digest && s.artifact.tenant_id == e.tenant_id
        }) {
            return Err(StoreError::Conflict(
                "evidence references an artifact outside its organization".into(),
            ));
        }
        if e.check_run_id.is_some() {
            return Err(StoreError::Conflict("unknown check run".into()));
        }
        let mut all = self.evidence.lock().expect("lock");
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

    async fn insert_verdict(&self, v: NewVerdict) -> Result<StoredVerdict, StoreError> {
        self.up()?;
        if !self.contract_in_org(v.contract_id, &v.tenant_id) {
            return Err(StoreError::Conflict(
                "verdict references a contract outside its organization".into(),
            ));
        }
        if v.environment_id.is_empty() {
            return Err(StoreError::Conflict(
                "a verdict must name the environment it was judged in".into(),
            ));
        }
        // The rules the databases enforce with CHECK constraints.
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
            return Err(StoreError::Conflict(
                "a verdict needs a known decision and states, and a scope exactly on accept".into(),
            ));
        }
        let mut all = self.verdicts.lock().expect("lock");
        if all.iter().any(|s| {
            s.verdict.contract_id == v.contract_id
                && s.verdict.contract_version == v.contract_version
                && s.verdict.artifact_digest == v.artifact_digest
                && s.verdict.environment_id == v.environment_id
                && s.verdict.evaluator_version == v.evaluator_version
        }) {
            return Err(StoreError::Conflict("verdict identity exists".into()));
        }
        let s = StoredVerdict {
            id: all.len() as i64 + 1,
            verdict: v,
            issued_at: chrono::Utc::now(),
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
            .find(|s| {
                s.verdict.contract_id == contract_id
                    && s.verdict.artifact_digest == artifact_digest
                    && s.verdict.environment_id == environment_id
                    && s.verdict.evaluator_version == evaluator_version
            })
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
        let boomerangs: std::collections::HashSet<i64> = self
            .outcomes
            .lock()
            .expect("lock")
            .iter()
            .filter(|o| {
                o.outcome.tenant_id == tenant_id && o.outcome.label == OutcomeLabel::Boomerang
            })
            .map(|o| o.outcome.verdict_id)
            .collect();
        // One piece of work per (contract, files): its first accept, and the
        // first of its accepts that came back.
        type Work = (chrono::DateTime<chrono::Utc>, i64, Option<i64>);
        let mut work: HashMap<(i64, String), Work> = HashMap::new();
        for v in self.verdicts.lock().expect("lock").iter() {
            if v.verdict.tenant_id != tenant_id || !v.verdict.accepted() {
                continue;
            }
            let back = boomerangs.contains(&v.id).then_some(v.id);
            let e = work
                .entry((v.verdict.contract_id, v.verdict.artifact_digest.clone()))
                .or_insert((v.issued_at, v.id, back));
            e.0 = e.0.min(v.issued_at);
            e.1 = e.1.min(v.id);
            e.2 = match (e.2, back) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        let mut work: Vec<Work> = work.into_values().collect();
        work.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
        let mut out = ObservedAccepts::default();
        for (first_at, first_verdict_id, boomerang_verdict_id) in work {
            if first_at > observed_before {
                out.pending += 1;
                out.came_back += i64::from(boomerang_verdict_id.is_some());
            } else if out.accepts.len() < limit as usize {
                out.accepts.push(ObservedAccept {
                    first_verdict_id,
                    boomerang_verdict_id,
                });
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
        self.idem
            .lock()
            .expect("lock")
            .remove(&(s.into(), k.into()));
        Ok(())
    }
}
