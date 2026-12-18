//! Storage for oss-verdict's own records, behind one [`Store`] trait with three
//! backends (in memory, SQLite and Postgres, chosen by [`StoreUrl`]), plus a
//! read-only seam over raw OTel data in ClickHouse.

pub mod canon;
pub mod fact;
pub mod feed;
pub mod mem;
pub mod open;
pub mod otel;
pub mod otlp;
pub mod pg;
pub mod sqlite;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub use fact::{
    ingest, Checkpoint, EventConflict, FactStore, IngestStats, MemFactStore, SpanConflict,
    ThreadSummary, TraceCheck, TraceCorrection, UpsertOutcome,
};
pub use feed::{
    PageRow, PollError, PollReport, Rejected, RejectedEvent, SpanPosition, SpanSource, TraceFeed,
};
pub use mem::MemStore;
pub use open::{redact_url, OpenError, StoreUrl};
pub use otel::{ClickHouseOtelReader, OtelReader, ProbeCause, ProbeError, SpanRow};
pub use pg::{PgFactStore, PgStore};
pub use sqlite::SqliteStore;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("store unavailable: {0}")]
    Unavailable(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("not implemented: {0}")]
    NotImplemented(&'static str),
    /// A fault on the service side, such as a row that cannot be decoded.
    #[error("internal: {0}")]
    Internal(String),
    /// The store refused the data itself: a value it cannot hold or a row
    /// too large. The same data fails the same way every time.
    #[error("refused: {0}")]
    Refused(String),
}

impl StoreError {
    /// Whether the store refused the data it was given (`Conflict` or
    /// `Refused`), rather than failing for a reason of its own that a retry
    /// may not meet.
    pub fn refuses_the_data(&self) -> bool {
        matches!(self, Self::Conflict(_) | Self::Refused(_))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContractKey {
    pub tenant: String,
    pub project: String,
    pub thread: String,
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewContract {
    pub key: ContractKey,
    pub digest: String,
    pub author_model: String,
    pub checks: serde_json::Value,
    pub decision_refs: Vec<String>,
    pub content_hashes: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredContract {
    pub id: i64,
    #[serde(flatten)]
    pub contract: NewContract,
    /// The typed obligations frozen with the contract (JSON array). Empty for a
    /// contract frozen without obligations.
    #[serde(default)]
    pub obligations: serde_json::Value,
    pub frozen_at: DateTime<Utc>,
}

impl StoredContract {
    /// Ids of the obligations whose `decision_ref` is a string exactly equal
    /// to `decision_ref`, in frozen order; obligations without a string `id`
    /// are skipped. This is what "cites" means: the SQL stores implement the
    /// same test, and the conformance suite holds them to it.
    pub fn obligations_citing(&self, decision_ref: &str) -> Vec<String> {
        self.obligations
            .as_array()
            .into_iter()
            .flatten()
            .filter(|o| o["decision_ref"].as_str() == Some(decision_ref))
            .filter_map(|o| o["id"].as_str().map(str::to_owned))
            .collect()
    }
}

/// Register an Attempt. `id` is caller-supplied. `tenant_id` is
/// the organization; `principal_*` are stored verbatim and not verified.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewAttempt {
    pub id: String,
    pub thread_id: String,
    pub contract_id: i64,
    pub tenant_id: String,
    pub project_id: String,
    pub principal_issuer: String,
    pub principal_subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_settings: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolset_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shim_policy_version: Option<String>,
    #[serde(default)]
    pub active_shims: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_artifact_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredAttempt {
    #[serde(flatten)]
    pub attempt: NewAttempt,
    #[serde(flatten)]
    pub work: AttemptWork,
    pub started_at: DateTime<Utc>,
}

/// What an attempt's work was and what it took, stored on the attempt beside
/// its model and harness. Each field is optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AttemptWork {
    /// The kind of work, such as `fix`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// What the attempt cost, in US dollars: a finite number, 0 or more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// How long the work took, in seconds: a finite number, 0 or more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f64>,
}

impl AttemptWork {
    /// Refuse a cost or a duration that is not a finite number of 0 or more.
    pub fn validate(&self) -> Result<(), &'static str> {
        let ok = |v: Option<f64>| v.is_none_or(|v| v.is_finite() && v >= 0.0);
        if !ok(self.cost_usd) {
            return Err("cost_usd must be a finite number, 0 or more");
        }
        if !ok(self.duration_secs) {
            return Err("duration_secs must be a finite number, 0 or more");
        }
        Ok(())
    }
}

/// The attempt label that [`group_attempts`] groups by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptLabel {
    Model,
    Harness,
    Kind,
}

impl AttemptLabel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Harness => "harness",
            Self::Kind => "kind",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "model" => Some(Self::Model),
            "harness" => Some(Self::Harness),
            "kind" => Some(Self::Kind),
            _ => None,
        }
    }
}

/// One attempt as [`Store::attempt_tallies`] reads it: its labels, what it
/// took, the decision of the verdict its run issued (none for an attempt
/// recorded without a run, or by a version that did not link the two), and
/// whether that verdict accepted and has a boomerang outcome.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttemptTally {
    pub model: Option<String>,
    pub harness: Option<String>,
    pub work: AttemptWork,
    pub decision: Option<String>,
    pub boomerang: bool,
}

/// The attempts that share one value of a label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttemptGroup {
    /// The label's value; `(none)` for attempts without one.
    pub key: String,
    pub attempts: i64,
    /// Attempts whose verdict accepted.
    pub accepted: i64,
    /// Attempts whose verdict rejected.
    pub rejected: i64,
    /// Accepted attempts whose verdict has a boomerang outcome.
    pub boomerangs: i64,
    /// The total of the costs recorded; attempts without one add nothing.
    pub cost_usd: f64,
    /// The total of the durations recorded; attempts without one add nothing.
    pub duration_secs: f64,
}

/// The key of the group of attempts that have no value for the label.
pub const NO_LABEL: &str = "(none)";

/// Group `tallies` by `by`, one group per value, ordered by value with
/// [`NO_LABEL`] last.
pub fn group_attempts(tallies: &[AttemptTally], by: AttemptLabel) -> Vec<AttemptGroup> {
    let mut groups: std::collections::BTreeMap<(bool, String), AttemptGroup> =
        std::collections::BTreeMap::new();
    for t in tallies {
        let value = match by {
            AttemptLabel::Model => &t.model,
            AttemptLabel::Harness => &t.harness,
            AttemptLabel::Kind => &t.work.kind,
        };
        let key = value.clone().unwrap_or_else(|| NO_LABEL.to_owned());
        let g = groups
            .entry((value.is_none(), key.clone()))
            .or_insert_with(|| AttemptGroup {
                key,
                attempts: 0,
                accepted: 0,
                rejected: 0,
                boomerangs: 0,
                cost_usd: 0.0,
                duration_secs: 0.0,
            });
        let accepted = t.decision.as_deref() == Some(ACCEPT);
        g.attempts += 1;
        g.accepted += i64::from(accepted);
        g.rejected += i64::from(t.decision.as_deref() == Some(REJECT));
        g.boomerangs += i64::from(accepted && t.boomerang);
        g.cost_usd += t.work.cost_usd.unwrap_or(0.0);
        g.duration_secs += t.work.duration_secs.unwrap_or(0.0);
    }
    // Sums of decimal amounts are kept to nine places, so 0.01 + 0.2 is 0.21.
    let round = |x: f64| (x * 1e9).round() / 1e9;
    groups
        .into_values()
        .map(|g| AttemptGroup {
            cost_usd: round(g.cost_usd),
            duration_secs: round(g.duration_secs),
            ..g
        })
        .collect()
}

/// Record an Artifact. `artifact_digest` is opaque and stored
/// verbatim; the service never recomputes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewArtifact {
    pub artifact_digest: String,
    pub kind: String,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    pub thread_id: String,
    pub tenant_id: String,
    pub principal_issuer: String,
    pub principal_subject: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredArtifact {
    #[serde(flatten)]
    pub artifact: NewArtifact,
    pub recorded_at: DateTime<Utc>,
}

/// Attach Evidence to an obligation. `check_run_id` references the
/// raw Observation when the producer is a Check; `observation` carries the
/// structured result otherwise. There is no decision field here: a
/// producer records observations and cannot write the acceptance decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewEvidence {
    pub contract_id: i64,
    pub obligation_id: String,
    pub attempt_id: String,
    pub artifact_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub procedure_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub procedure_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub producer_identity: Option<String>,
    pub tenant_id: String,
    pub principal_issuer: String,
    pub principal_subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_run_id: Option<i64>,
    #[serde(default)]
    pub observation: serde_json::Value,
    #[serde(default)]
    pub limitations: Vec<String>,
    pub collection_status: String,
    pub artifact_match: bool,
}

impl NewEvidence {
    /// Check the fields the verdict rules read, so a malformed observation is
    /// refused at write time instead of being judged as something else later.
    /// Postgres enforces the same rules with CHECK constraints.
    pub fn validate(&self) -> Result<(), &'static str> {
        if !matches!(
            self.observation.get("result").and_then(|v| v.as_str()),
            Some("pass" | "fail" | "error" | "skip")
        ) {
            return Err("observation.result must be one of pass, fail, error, skip");
        }
        if let Some(c) = self.observation.get("confidence") {
            if !c.as_f64().is_some_and(|c| (0.0..=1.0).contains(&c)) {
                return Err("observation.confidence must be a number from 0 to 1");
            }
        }
        if !matches!(self.collection_status.as_str(), "complete" | "partial") {
            return Err("collection_status must be complete or partial");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredEvidence {
    pub id: i64,
    #[serde(flatten)]
    pub evidence: NewEvidence,
    pub collected_at: DateTime<Utc>,
}

/// Exact change revision a controller associates with an existing verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeVerdict {
    pub tenant_id: String,
    pub project_id: String,
    pub thread_id: String,
    pub repository_id: String,
    pub head_sha: String,
}

/// Lookup filter for `verdicts_for_decision`. Pages go newest first: pass the
/// smallest id of one page as `before` to get the next.
#[derive(Debug, Clone, PartialEq)]
pub struct DecisionFilter {
    pub tenant_id: String,
    pub decision_ref: String,
    pub before: Option<i64>,
    pub limit: u32,
}

/// Lookup filter for `query_evidence`.
#[derive(Debug, Clone, PartialEq)]
pub struct EvidenceFilter {
    pub tenant_id: String,
    pub contract_id: i64,
    pub obligation_id: Option<String>,
    pub artifact_digest: Option<String>,
}

/// One per-obligation row of a Verdict. The server computes
/// `state` via the frozen schema rules; the store persists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerdictObligationRow {
    pub obligation_id: String,
    pub state: String,
    #[serde(default)]
    pub evidence_ids: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The decision text a verdict that accepted carries.
pub const ACCEPT: &str = oss_verdict_schema::verdict::Decision::Accept.as_str();
/// The decision text a verdict that rejected carries.
pub const REJECT: &str = oss_verdict_schema::verdict::Decision::Reject.as_str();

impl NewVerdict {
    /// Whether this verdict accepted.
    pub fn accepted(&self) -> bool {
        self.decision == ACCEPT
    }
}

/// Issue a Verdict. A verdict judges one artifact in one environment: its
/// key is `(contract_id, contract_version, artifact_digest,
/// evaluator_version, environment_id)`. A key holds one verdict per
/// revision (see [`StoredVerdict::revision`]), and its newest revision is
/// the one that counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewVerdict {
    pub contract_id: i64,
    pub contract_version: i32,
    pub artifact_digest: String,
    /// The environment the verdict was judged in; only evidence collected
    /// there was weighed. Empty for a verdict a Postgres store issued before
    /// environments were recorded (migration 0010).
    pub environment_id: String,
    pub evaluator_version: String,
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_scope: Option<serde_json::Value>,
    #[serde(default)]
    pub limitations: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
    pub runner_id: String,
    pub tenant_id: String,
    pub principal_issuer: String,
    pub principal_subject: String,
    pub obligations: Vec<VerdictObligationRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredVerdict {
    pub id: i64,
    #[serde(flatten)]
    pub verdict: NewVerdict,
    pub issued_at: DateTime<Utc>,
    /// Which verdict this is for its contract, artifact, environment and
    /// evaluator: 1 for the first, and one more for each time it was redone.
    /// The highest is the one that counts; the earlier ones stay stored.
    #[serde(default = "first_revision")]
    pub revision: i32,
    /// The id of the verdict this one replaced; none for revision 1.
    #[serde(default)]
    pub revises: Option<i64>,
    /// Why the verdict was redone; none for revision 1.
    #[serde(default)]
    pub redo_reason: Option<String>,
}

/// The revision of a verdict that was never redone, and of one read from a
/// service that predates revisions.
fn first_revision() -> i32 {
    1
}

/// A request to redo a verdict: run the checks again for the same contract,
/// artifact and environment, and store the result as the next revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Redo {
    /// The id of the verdict to replace. It must be the newest revision.
    pub revises: i64,
    /// Why the verdict is redone, kept with the new revision.
    pub reason: String,
}

/// Why [`Store::record_run`] stored nothing for a redo whose verdict is not
/// the newest revision any more.
pub const REDO_STALE: &str =
    "the verdict to redo is not the newest for this contract, artifact, environment and \
     evaluator: it was already redone";
/// Why [`Store::record_run`] stored nothing for a redo of files that have no
/// verdict.
pub const REDO_NOTHING: &str =
    "there is no verdict to redo for this contract, artifact, environment and evaluator";

/// The revision a run's verdict is stored as, given the newest verdict for
/// its key (`(id, revision)`) and the redo it asks for; or the `Conflict`
/// that refuses the run. Every backend decides by this, inside the
/// transaction that stores the run.
pub(crate) fn next_revision(
    newest: Option<(i64, i32)>,
    redo: Option<&Redo>,
) -> Result<i32, StoreError> {
    match (newest, redo) {
        (None, None) => Ok(1),
        (Some(_), None) => Err(StoreError::Conflict(VERDICT_EXISTS.into())),
        (None, Some(_)) => Err(StoreError::Conflict(REDO_NOTHING.into())),
        (Some((id, revision)), Some(redo)) if id == redo.revises => Ok(revision + 1),
        (Some(_), Some(_)) => Err(StoreError::Conflict(REDO_STALE.into())),
    }
}

/// Why [`Store::record_run`] stored nothing when the run's verdict was
/// already issued and the run did not ask to redo it.
pub const VERDICT_EXISTS: &str =
    "a verdict already exists for this contract, artifact, environment and evaluator";

/// One run to record whole: its attempt, the evidence its checks produced and
/// the verdict that weighed exactly that evidence. See [`Store::record_run`].
#[derive(Debug, Clone, PartialEq)]
pub struct NewRun {
    pub attempt: NewAttempt,
    /// What the attempt's work was and what it took, stored on the attempt.
    pub work: AttemptWork,
    /// The evaluated artifact, registered if its organization has not yet.
    pub artifact: NewArtifact,
    /// The run's evidence, in the order it is stored.
    pub evidence: Vec<NewEvidence>,
    /// The verdict. Its rows' `evidence_ids` are not read: the store sets
    /// them from `weighed`.
    pub verdict: NewVerdict,
    /// For each row of `verdict.obligations`, in order, the positions in
    /// `evidence` of the evidence it weighed.
    pub weighed: Vec<Vec<usize>>,
    /// Store the verdict as the next revision, replacing the newest one,
    /// instead of as the first. `None` for a run of files not judged yet.
    pub redo: Option<Redo>,
}

impl NewRun {
    /// The verdict, each row citing the ids its weighed evidence was stored
    /// under: `ids[i]` is the id of `evidence[i]`.
    pub fn verdict_citing(&self, ids: &[i64]) -> Result<NewVerdict, StoreError> {
        let bad = || StoreError::Internal("a run's weighed evidence does not match it".into());
        if ids.len() != self.evidence.len() || self.weighed.len() != self.verdict.obligations.len()
        {
            return Err(bad());
        }
        let mut verdict = self.verdict.clone();
        for (row, weighed) in verdict.obligations.iter_mut().zip(&self.weighed) {
            row.evidence_ids = weighed
                .iter()
                .map(|at| ids.get(*at).copied().ok_or_else(bad))
                .collect::<Result<_, _>>()?;
        }
        Ok(verdict)
    }
}

/// A recorded run, as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredRun {
    pub attempt: StoredAttempt,
    /// In the order given.
    pub evidence: Vec<StoredEvidence>,
    pub verdict: StoredVerdict,
}

/// All correction reports in an organization, including superseded acceptances.
/// These are reported outcomes. They do not prove delivery or causality.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorrectionHistory {
    pub reports: i64,
    pub corrected_acceptances: i64,
    pub manual: i64,
    pub trace: i64,
}

pub(crate) fn prepare_repair(o: &mut NewOutcome, correction: i64) -> Result<(), StoreError> {
    if o.source != OutcomeSource::Manual
        || o.label != OutcomeLabel::Boomerang
        || o.trace_event_id.is_some()
        || o.cites.is_some()
        || correction <= o.verdict_id
    {
        return Err(StoreError::Conflict("invalid repair declaration".into()));
    }
    o.cites = Some(format!("verdict:{correction}"));
    Ok(())
}

impl NewOutcome {
    pub(crate) fn same_repair(&self, other: &Self) -> bool {
        self.tenant_id == other.tenant_id
            && self.verdict_id == other.verdict_id
            && self.source == other.source
            && self.label == other.label
            && self.cites == other.cites
    }
}

impl StoredOutcome {
    fn replay_repair(self, requested: &NewOutcome) -> Result<Self, StoreError> {
        if &self.outcome == requested {
            Ok(self)
        } else {
            Err(StoreError::Conflict(
                "this pair already has a repair declaration with different details".into(),
            ))
        }
    }
}

pub(crate) const INVALID_REPAIR: &str =
    "a repair needs two current acceptances of different files in the same project";

/// What happened to accepted work afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeLabel {
    /// It had to be corrected after acceptance.
    Boomerang,
    /// It was looked at later and held.
    Clean,
}

/// Who said so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeSource {
    /// A person, through the API or CLI.
    Manual,
    /// A trace event, such as a correction after acceptance.
    Trace,
}

impl OutcomeLabel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Boomerang => "boomerang",
            Self::Clean => "clean",
        }
    }
    pub fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            "boomerang" => Ok(Self::Boomerang),
            "clean" => Ok(Self::Clean),
            _ => Err(StoreError::Internal(format!("unknown outcome label {s:?}"))),
        }
    }
}

impl OutcomeSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Trace => "trace",
        }
    }
    pub fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            "manual" => Ok(Self::Manual),
            "trace" => Ok(Self::Trace),
            _ => Err(StoreError::Internal(format!(
                "unknown outcome source {s:?}"
            ))),
        }
    }
}

/// An outcome to record against an accepted verdict. A `Trace` outcome
/// carries the trace event it came from, and only a `Trace` outcome does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewOutcome {
    pub tenant_id: String,
    pub verdict_id: i64,
    pub label: OutcomeLabel,
    pub source: OutcomeSource,
    #[serde(default)]
    pub cites: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub trace_event_id: Option<String>,
    pub principal_issuer: String,
    pub principal_subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredOutcome {
    pub id: i64,
    #[serde(flatten)]
    pub outcome: NewOutcome,
    pub recorded_at: DateTime<Utc>,
}

/// Two views of the same current acceptances, newest first.
///
/// One piece of accepted work is one set of files accepted under one
/// contract version, in however many environments it was accepted. The
/// age filter is independent of outcomes. Age by itself is never proof
/// that the files held.
///
/// Only verdicts that count are read: of the revisions for one set of files
/// in one environment, the newest. A verdict that was redone, and the
/// outcomes recorded on it, are left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObservedAccepts {
    /// Up to the requested limit, regardless of age.
    pub latest: Vec<ObservedAccept>,
    /// Up to the same limit, among file sets old enough for the window.
    pub accepts: Vec<ObservedAccept>,
    /// Accepted work still inside its window.
    pub pending: i64,
    /// Of `pending`, the work that already came back.
    pub came_back: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedAccept {
    /// The work's first accepted verdict.
    pub first_verdict_id: i64,
    /// The first of the work's accepted verdicts that has a boomerang, if any.
    pub boomerang_verdict_id: Option<i64>,
    /// The first accepted result across the environments that still count.
    pub first_at: DateTime<Utc>,
    /// Earliest correction and latest positive follow-up, by store time.
    pub corrected_at: Option<DateTime<Utc>>,
    pub clean_at: Option<DateTime<Utc>>,
}

/// The newest accepted verdict, in one organization, for files that an
/// attempt on a trace thread produced evidence for. A verdict that was
/// redone does not count; its newest revision does, when it accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceAccept {
    pub tenant_id: String,
    pub verdict_id: i64,
}

/// Result of claiming an Idempotency-Key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdemClaim {
    /// First time seen; caller must `idem_complete` or `idem_release`.
    New,
    /// Same key and same request hash, already completed with this status.
    Replay { status: u16 },
    /// Same key, request still in flight.
    InProgress,
    /// Same key, different request hash.
    Mismatch,
}

#[async_trait]
pub trait Store: Send + Sync + 'static {
    async fn ping(&self) -> Result<(), StoreError>;
    /// Finish writing and release the store. Records are durable before
    /// this; a local file is left complete on its own, unless another
    /// process is still using it (then this returns `Ok` and that process
    /// completes it). An error is a failure to complete it otherwise.
    async fn close(&self) -> Result<(), StoreError> {
        Ok(())
    }
    /// Latest applied migration version, if any.
    async fn migration_version(&self) -> Result<Option<i64>, StoreError>;

    /// Insert-only. Fails with `Conflict` if the identity already exists.
    /// Freezes the contract with no obligations; the obligation-carrying path is
    /// [`Store::insert_contract_with_obligations`].
    async fn insert_contract(&self, c: NewContract) -> Result<StoredContract, StoreError> {
        self.insert_contract_with_obligations(c, serde_json::Value::Array(Vec::new()))
            .await
    }
    /// Freeze a contract together with its typed obligations. Insert-only.
    async fn insert_contract_with_obligations(
        &self,
        c: NewContract,
        obligations: serde_json::Value,
    ) -> Result<StoredContract, StoreError>;
    async fn get_contract(&self, key: &ContractKey) -> Result<Option<StoredContract>, StoreError>;
    /// Look a contract up by its id within one organization.
    async fn get_contract_by_id(
        &self,
        tenant_id: &str,
        id: i64,
    ) -> Result<Option<StoredContract>, StoreError>;

    /// Register an Attempt. Insert-only; a repeated id is a `Conflict`.
    async fn insert_attempt(&self, a: NewAttempt) -> Result<StoredAttempt, StoreError> {
        self.insert_attempt_with(a, AttemptWork::default()).await
    }
    /// Register an Attempt with what its work was and what it took, as
    /// [`Store::insert_attempt`] does.
    async fn insert_attempt_with(
        &self,
        a: NewAttempt,
        work: AttemptWork,
    ) -> Result<StoredAttempt, StoreError>;
    /// This organization's attempts started at or after `since`, each with
    /// the verdict its run issued (see [`AttemptTally`]), in no set order.
    async fn attempt_tallies(
        &self,
        tenant_id: &str,
        since: DateTime<Utc>,
    ) -> Result<Vec<AttemptTally>, StoreError>;
    /// Attempt ids are unique only within an organization.
    async fn get_attempt(
        &self,
        tenant_id: &str,
        id: &str,
    ) -> Result<Option<StoredAttempt>, StoreError>;

    /// Record an Artifact. Insert-only; a repeated `(tenant_id, artifact_digest)`
    /// is a `Conflict`, and the same digest in another organization is a
    /// separate row.
    async fn insert_artifact(&self, a: NewArtifact) -> Result<StoredArtifact, StoreError>;

    /// Attach Evidence to an obligation. Insert-only.
    async fn insert_evidence(&self, e: NewEvidence) -> Result<StoredEvidence, StoreError>;
    /// Register the evaluated artifact if this organization has not yet, and
    /// attach the evidence, in one transaction: a refused evidence row leaves
    /// no artifact behind. An already registered artifact keeps its first
    /// descriptor.
    async fn attach_evidence(
        &self,
        a: NewArtifact,
        e: NewEvidence,
    ) -> Result<StoredEvidence, StoreError>;
    async fn query_evidence(&self, f: &EvidenceFilter) -> Result<Vec<StoredEvidence>, StoreError>;

    /// The latest evidence (highest id) each procedure produced for a
    /// contract, for any artifact, ordered by id: at most one piece per
    /// `procedure_id`, and none for evidence without one. With
    /// `environment_id`, only evidence collected in that environment counts;
    /// without, evidence of any environment, or of none.
    async fn latest_evidence_per_procedure(
        &self,
        tenant_id: &str,
        contract_id: i64,
        environment_id: Option<&str>,
    ) -> Result<Vec<StoredEvidence>, StoreError>;

    /// Record a run in one transaction: its attempt, its artifact (as
    /// [`Store::attach_evidence`] registers one), its evidence and its
    /// verdict, whose rows cite the evidence just stored. All of it is
    /// stored or none of it. A verdict that already exists for the same
    /// contract, artifact, environment and evaluator is a `Conflict`, as is
    /// anything the separate inserts would refuse.
    ///
    /// With [`NewRun::redo`], the verdict is stored as the next revision
    /// instead: the newest verdict for that key must be the one the redo
    /// names, else the run is a `Conflict` (there is none, or another run
    /// redid it first). Of two runs redoing the same verdict at once, one is
    /// stored.
    async fn record_run(&self, run: NewRun) -> Result<StoredRun, StoreError>;

    /// Issue a Verdict with its per-obligation rows in one transaction, as
    /// revision 1. Insert-only; a repeated `(contract_id, contract_version,
    /// artifact_digest, evaluator_version, environment_id)` is a `Conflict`,
    /// whatever its revisions.
    async fn insert_verdict(&self, v: NewVerdict) -> Result<StoredVerdict, StoreError>;
    /// The verdict that counts for this contract, artifact, environment and
    /// evaluator: the newest revision.
    async fn get_verdict(
        &self,
        key: &ContractKey,
        artifact_digest: &str,
        environment_id: &str,
        evaluator_version: &str,
    ) -> Result<Option<StoredVerdict>, StoreError>;
    /// Verdicts matching `f`: in its organization, whose contract has an
    /// obligation citing its decision (see
    /// [`StoredContract::obligations_citing`]), with ids below `before` when
    /// set, newest first, at most `limit`. Every revision is listed, each
    /// with its `revision`.
    async fn verdicts_for_decision(
        &self,
        f: &DecisionFilter,
    ) -> Result<Vec<StoredVerdict>, StoreError>;

    /// The verdict with this id in this organization, whether or not it
    /// was redone since.
    async fn get_verdict_by_id(
        &self,
        tenant_id: &str,
        id: i64,
    ) -> Result<Option<StoredVerdict>, StoreError>;
    /// Verdict IDs for this exact change revision, in insertion order.
    async fn change_verdicts(&self, binding: &ChangeVerdict) -> Result<Vec<i64>, StoreError>;
    /// Record an outcome. Insert-only. Only an accepted verdict takes one: a
    /// verdict outside the organization or one that did not accept is a
    /// `Conflict`, and so is a trace event already recorded anywhere.
    async fn insert_outcome(&self, o: NewOutcome) -> Result<StoredOutcome, StoreError>;
    /// Validate both current verdicts and record the declaration atomically.
    /// An exact replay confirms a past declaration even after a redo.
    /// A new declaration requires both verdicts to still be current.
    async fn declare_repair(
        &self,
        outcome: NewOutcome,
        correction: i64,
    ) -> Result<StoredOutcome, StoreError>;
    /// Report history independently of the active revision and observation window.
    async fn correction_history(&self, tenant: &str) -> Result<CorrectionHistory, StoreError>;
    /// One verdict's outcomes, oldest first.
    async fn outcomes_for_verdict(
        &self,
        tenant_id: &str,
        verdict_id: i64,
    ) -> Result<Vec<StoredOutcome>, StoreError>;
    /// This organization's accepted work (see [`ObservedAccepts`]): the
    /// newest `limit` pieces overall and the newest `limit` whose first accept was issued at or before
    /// `observed_before`, newest first by that accept; and how many pieces
    /// are still inside the window, with how many of those already came back.
    async fn observed_accepts(
        &self,
        tenant_id: &str,
        observed_before: DateTime<Utc>,
        limit: u32,
    ) -> Result<ObservedAccepts, StoreError>;
    /// For each organization, its newest accepted verdict issued at or before
    /// `at` for files (under the same contract) that an attempt recorded on
    /// trace thread `thread` gave evidence for, newest first, for at most
    /// `limit` organizations. An attempt whose thread is just its contract's
    /// own `thread` was not recorded on a trace thread and never matches.
    /// The caller decides what an answer from several organizations means.
    async fn accepts_from_trace_thread(
        &self,
        thread: &str,
        at: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<TraceAccept>, StoreError>;

    async fn idem_claim(
        &self,
        scope: &str,
        key: &str,
        request_hash: &str,
    ) -> Result<IdemClaim, StoreError>;
    async fn idem_complete(&self, scope: &str, key: &str, status: u16) -> Result<(), StoreError>;
    /// Forget an uncompleted claim so it can be retried; a completed claim is kept.
    async fn idem_release(&self, scope: &str, key: &str) -> Result<(), StoreError>;
}
