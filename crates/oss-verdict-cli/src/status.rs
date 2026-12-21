//! A read-only view for a terminal or an MCP client. The service decides
//! the verdict. In particular, an optional failure does not overturn it.

mod text;

use crate::api::Api;
use crate::artifact::{Source, TrackedList};
use crate::contract::Project;
use crate::flow::{self, Judged, Report};
use crate::{
    Error, Result, EXIT_ACCEPT, EXIT_ERROR, EXIT_REJECT, EXIT_UNAVAILABLE, EXIT_UNDECIDED,
};
use oss_verdict_schema::obligation::Obligation;
use oss_verdict_schema::verdict::{Decision, ObligationState};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use tokio::io::AsyncReadExt;

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum StatusFormat {
    /// Short summary and the obligations that still need attention
    Text,
    /// Every obligation with its source, evidence and any proposed actions
    Full,
    /// The status object, distinct from the stored record printed by show
    Json,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Passed,
    Failed,
    NeedsEvidence,
    Running,
    NotRun,
    OutOfDate,
    Error,
    Unavailable,
    NoContract,
    MergedWithFailures,
}

// Declaration order is display order. Preserve contract order within a group.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum State {
    Fixing,
    Failed,
    NeedsEvidence,
    Running,
    NotRun,
    Passed,
}

impl State {
    fn result(self) -> Option<Decision> {
        match self {
            Self::Fixing | Self::Failed => Some(Decision::Reject),
            Self::NeedsEvidence => Some(Decision::GatherEvidence),
            Self::Passed => Some(Decision::Accept),
            Self::Running | Self::NotRun => None,
        }
    }
}

#[derive(Default, Serialize, Deserialize, PartialEq, Eq)]
struct Counts {
    passed: usize,
    fixing: usize,
    failed: usize,
    needs_evidence: usize,
    running: usize,
    not_run: usize,
}

impl Counts {
    fn of(rows: &[Row]) -> Self {
        let mut c = Self::default();
        for row in rows {
            match row.status {
                State::Passed => c.passed += 1,
                State::Fixing => c.fixing += 1,
                State::Failed => c.failed += 1,
                State::NeedsEvidence => c.needs_evidence += 1,
                State::Running => c.running += 1,
                State::NotRun => c.not_run += 1,
            }
        }
        c
    }
}

#[derive(Serialize, Deserialize)]
struct Row {
    id: String,
    name: String,
    status: State,
    result: Option<Decision>,
    value: Option<String>,
    claim: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    falsifier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limitations: Option<String>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    model_proof: Option<Value>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    model_proof_evidence_id: Option<i64>,
    source: Option<Origin>,
    evidence_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mandatory: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    applicability: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Origin {
    kind: String,
    id: Option<String>,
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    url: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Contract {
    written_by: Option<String>,
    // The author's name in a local contract is self-reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    declared_author: Option<String>,
    locked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    historical: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Screenshot {
    id: String,
    caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    binding: Option<String>,
    side: Option<String>,
    status: String,
    url: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Run {
    commit: Option<String>,
    current_commit: Option<String>,
    ran_at: Option<String>,
    out_of_date: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifact_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    environment_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Mode {
    setting: String,
    settings_url: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Merge {
    Pending {
        allowed: bool,
        fixes_running: usize,
        on_merge: Option<String>,
    },
    Done {
        merged: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        follow_up_thread: Option<FollowUp>,
    },
}

#[derive(Serialize, Deserialize)]
struct FollowUp {
    url: Option<String>,
    obligations: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Behavior {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    proposals: Vec<Proposal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limit_reached: Option<bool>,
    subjects: [String; 2],
    compared: u64,
    changed: u64,
    unchanged: u64,
    differences: Vec<BehaviorChange>,
    unresolved: Vec<Unresolved>,
}

#[derive(Serialize, Deserialize)]
struct Proposal {
    example_index: usize,
    question: String,
}
#[derive(Serialize, Deserialize)]
struct BehaviorChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    variation: Option<String>,
    input: Value,
    before: serde_json::Map<String, Value>,
    after: serde_json::Map<String, Value>,
}

#[derive(Serialize, Deserialize)]
struct Unresolved {
    input: Value,
    reason: String,
}

impl Behavior {
    fn valid(&self, change: &Value, run: Option<&Run>) -> bool {
        let [base, head] = &self.subjects;
        let revision =
            |id: &str| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit());
        let mut inputs = std::collections::BTreeSet::new();
        base != head
            && revision(base)
            && revision(head)
            && run.is_some_and(|r| {
                !r.out_of_date
                    && r.commit.as_ref() == Some(head)
                    && r.current_commit.as_ref() == Some(head)
            })
            && change
                .get("headSha")
                .is_some_and(|v| v.as_str() == Some(head.as_str()))
            && change
                .get("baseSha")
                .is_some_and(|v| v.as_str() == Some(base.as_str()))
            && self.changed.checked_add(self.unchanged) == Some(self.compared)
            && self.changed == self.differences.len() as u64
            && (self.compared > 0 || !self.unresolved.is_empty())
            && self
                .differences
                .iter()
                .all(|d| d.before != d.after && inputs.insert(d.input.to_string()))
            && self
                .unresolved
                .iter()
                .all(|u| inputs.insert(u.input.to_string()))
            && self
                .proposals
                .iter()
                .all(|p| p.example_index < self.differences.len())
            && self.unresolved.iter().all(|u| {
                matches!(
                    u.reason.as_str(),
                    "only_before" | "only_after" | "missing_or_inconsistent_output"
                )
            })
    }
}

#[derive(Serialize, Deserialize)]
pub struct Status {
    scope: String,
    verdict: Verdict,
    summary: String,
    next: Option<String>,
    counts: Counts,
    running: Option<Value>,
    contract: Option<Contract>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_result: Option<String>,
    obligations: Vec<Row>,
    #[serde(skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    behavior: Vec<Behavior>,
    screenshots: Vec<Screenshot>,
    run: Option<Run>,
    mode: Option<Mode>,
    merge: Option<Merge>,
    actions: Vec<String>,
    // The MCP envelope carries the change title outside the status.
    #[serde(skip)]
    title: Option<String>,
    // Only a local report can tell us whether show has output to inspect.
    #[serde(skip)]
    has_failure_output: bool,
}

impl Status {
    pub fn render(&self, format: StatusFormat) -> String {
        match format {
            StatusFormat::Json => {
                serde_json::to_string_pretty(self).expect("status serializes") + "\n"
            }
            StatusFormat::Full => self.text(true),
            StatusFormat::Text => self.text(false),
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self.verdict {
            Verdict::Passed => EXIT_ACCEPT,
            Verdict::Failed | Verdict::MergedWithFailures => EXIT_REJECT,
            Verdict::Error => EXIT_ERROR,
            Verdict::Unavailable => EXIT_UNAVAILABLE,
            _ => EXIT_UNDECIDED,
        }
    }

    /// Read an exported status or a single change from MCP. Never choose
    /// between changes silently, or dereference any link in the snapshot.
    pub async fn read(path: &Path) -> Result<Self> {
        let input = if path == Path::new("-") {
            let mut buf = Vec::new();
            tokio::io::stdin().read_to_end(&mut buf).await.map(|_| buf)
        } else {
            tokio::fs::read(path).await
        }
        .map_err(|e| Error::Local(format!("reading {}: {e}", path.display())))?;
        let invalid = |e: serde_json::Error| Error::Usage(format!("invalid status JSON: {e}"));
        let raw: Value = serde_json::from_slice(&input).map_err(invalid)?;
        let result = raw.get("result").unwrap_or(&raw);
        if result["isError"] == true || raw.get("error").is_some_and(|e| !e.is_null()) {
            return Err(Error::Usage("the MCP result reports an error".into()));
        }
        let content = result.get("structuredContent").unwrap_or(result);
        let change = if let Some(changes) = content["sourceChanges"].as_array() {
            let [only] = changes.as_slice() else {
                return Err(Error::Usage(
                    "pass the status for exactly one source change".into(),
                ));
            };
            only
        } else {
            content.get("sourceChange").unwrap_or(content)
        };
        let status = if change["verdict"].is_object() {
            &change["verdict"]
        } else {
            change
        };
        let mut s: Self = serde_json::from_value(status.clone()).map_err(invalid)?;
        if s.verdict == Verdict::Passed {
            if let Some(head) = change.get("headSha") {
                let head = head.as_str().filter(|h| !h.trim().is_empty());
                if !s.run.as_ref().is_some_and(|run| {
                    head.is_some()
                        && run.commit.as_deref() == head
                        && run.current_commit.as_deref() == head
                }) {
                    return Err(Error::Usage(
                        "the passed run does not identify the revision of this change".into(),
                    ));
                }
            }
        }
        // A comparison is informational. Do not carry it to a different pair
        // or let an old report set the decision on the current files.
        if !matches!(
            s.verdict,
            Verdict::OutOfDate
                | Verdict::NoContract
                | Verdict::Error
                | Verdict::Unavailable
                | Verdict::NotRun
                | Verdict::Running
        ) && s
            .contract
            .as_ref()
            .is_none_or(|c| c.historical != Some(true))
        {
            // A damaged optional comparison cannot invalidate the decision
            // or hide another comparison for which we have both revisions.
            s.behavior = status["behavior"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|value| serde_json::from_value::<Behavior>(value.clone()).ok())
                .filter(|b| b.valid(change, s.run.as_ref()))
                .collect();
        }
        // An imported summary cannot establish model evidence on its own.
        let current = change["latestChangeId"].is_null()
            && matches!(
                s.verdict,
                Verdict::Passed | Verdict::Failed | Verdict::MergedWithFailures
            )
            && s.contract
                .as_ref()
                .is_none_or(|c| c.historical != Some(true))
            && s.run.as_ref().is_some_and(|r| {
                !r.out_of_date
                    && r.commit.is_some()
                    && r.commit == r.current_commit
                    && r.commit.as_deref() == change["headSha"].as_str()
            });
        for row in &mut s.obligations {
            if matches!(
                row.value.as_deref(),
                Some("Model verified" | "Counterexample")
            ) {
                row.value = None;
            }
            if current {
                row.import_model(change);
            }
        }
        s.title = change["title"]
            .as_str()
            .or(content["title"].as_str())
            .map(str::to_owned);
        s.obligations.sort_by_key(|r| r.status);
        if !matches!(s.scope.as_str(), "release" | "thread")
            || s.counts != Counts::of(&s.obligations)
            || s.obligations.iter().any(|r| r.result != r.status.result())
            || (s.verdict == Verdict::Passed && !s.has_current_pass())
        {
            return Err(Error::Usage(
                "status disagrees with its obligations or run".into(),
            ));
        }
        Ok(s)
    }

    fn has_current_pass(&self) -> bool {
        let Some(run) = &self.run else { return false };
        // A local run can cover an uncommitted tree. In that case its digest
        // identifies the files. A digest cannot excuse two conflicting commits.
        let identified = match (&run.commit, &run.current_commit) {
            (Some(checked), Some(head)) => !checked.trim().is_empty() && checked == head,
            _ => run
                .artifact_digest
                .as_deref()
                .and_then(|digest| digest.strip_prefix("sha256:"))
                .is_some_and(|hash| {
                    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                }),
        };
        // Older senders omit the mandatory flag. Keep treating those rows
        // as mandatory. An explicitly optional-only list cannot pass.
        let mut ids = std::collections::BTreeSet::new();
        self.contract
            .as_ref()
            .is_none_or(|c| c.historical != Some(true))
            && self.obligations.iter().any(|r| r.mandatory != Some(false))
            && self
                .obligations
                .iter()
                .all(|r| !r.id.trim().is_empty() && ids.insert(&r.id))
            && !run.out_of_date
            && identified
            && self.next.is_none()
            && self.counts.passed > 0
            && self
                .obligations
                .iter()
                .all(|r| r.status == State::Passed || r.mandatory == Some(false))
    }

    fn empty(verdict: Verdict, summary: String) -> Self {
        Self {
            scope: "thread".into(),
            verdict,
            summary,
            next: None,
            counts: Counts::default(),
            running: None,
            contract: None,
            previous_result: None,
            obligations: vec![],
            behavior: vec![],
            screenshots: vec![],
            run: None,
            mode: None,
            merge: None,
            actions: vec![],
            title: None,
            has_failure_output: false,
        }
    }

    pub fn no_contract() -> Self {
        Self::empty(
            Verdict::NoContract,
            "Use verdict init to make a contract.".into(),
        )
    }

    pub fn error(e: &Error) -> Self {
        let verdict = if e.exit_code() == EXIT_UNAVAILABLE {
            Verdict::Unavailable
        } else {
            Verdict::Error
        };
        Self::empty(verdict, e.to_string())
    }

    /// Read exactly the contract version, files and environment `show` reads.
    /// An older verdict for other files is never presented as current.
    pub async fn local(
        api: &Api,
        p: &Project,
        env: &str,
        cache: Option<&Path>,
        tracked: Option<&TrackedList>,
    ) -> Result<Self> {
        Self::local_cached(api, p, env, cache, tracked, &mut None).await
    }

    pub(crate) async fn local_cached(
        api: &Api,
        p: &Project,
        env: &str,
        cache: Option<&Path>,
        tracked: Option<&TrackedList>,
        snapshot: &mut Option<crate::artifact::Artifact>,
    ) -> Result<Self> {
        let Some(frozen) = flow::get_contract(api, p).await? else {
            let next = if crate::init::has_placeholder(&p.contract) {
                format!(
                    "Set the test command in {}. Then use verdict freeze.",
                    p.file
                )
            } else {
                format!(
                    "Examine the contract. Then use {} freeze.",
                    crate::command::name()
                )
            };
            let mut status = Self::empty(Verdict::NoContract, next);
            status.contract = Some(Contract {
                written_by: None,
                declared_author: None,
                locked: false,
                historical: None,
                label: Some(p.label()),
            });
            return Ok(status);
        };
        let mut s = Self::empty(
            Verdict::NotRun,
            format!("No verdict for these files in {env}. Use verdict run."),
        );
        let author = &frozen.0.contract.author_model;
        s.contract = Some(Contract {
            written_by: None,
            declared_author: (author != "unspecified").then(|| author.clone()),
            locked: true,
            historical: None,
            label: Some(p.label()),
        });
        if !p.matches(&frozen.0)? || !p.unpinned(&frozen.0)?.is_empty() {
            s.verdict = Verdict::OutOfDate;
            s.summary = "The contract or a file it lists differs from the frozen version.".into();
            return Ok(s);
        }
        let artifact = match snapshot {
            Some(a) => a.clone(),
            None => {
                let a = flow::digest(p, Source::Auto, cache, tracked).await?;
                *snapshot = Some(a.clone());
                a
            }
        };
        if let Some(report) = flow::show_frozen(api, p, artifact, env, frozen).await? {
            s.has_failure_output = report.failure_output().next().is_some();
            s.verdict = match report.decision {
                Decision::Accept => Verdict::Passed,
                Decision::Reject => Verdict::Failed,
                Decision::GatherEvidence | Decision::Blocked | Decision::NeedsClarification => {
                    Verdict::NeedsEvidence
                }
            };
            s.next = report.verdict.verdict.next_action.clone();
            s.run = Some(Run {
                // HEAD can include none of the uncommitted work in the digest.
                commit: None,
                current_commit: report.artifact.commit().map(str::to_owned),
                ran_at: Some(report.verdict.issued_at.to_rfc3339()),
                out_of_date: false,
                artifact_digest: Some(report.artifact.digest().to_owned()),
                environment_id: Some(env.into()),
            });
            s.obligations = report
                .judged
                .iter()
                .map(|j| Row::judged(j, &report))
                .collect();
            s.obligations.sort_by_key(|r| r.status);
            s.counts = Counts::of(&s.obligations);
            s.summary = s.local_summary();
        } else {
            s.obligations = p
                .contract
                .obligations()
                .iter()
                .map(|o| Row::local(o, State::NotRun, None))
                .collect();
            s.counts.not_run = s.obligations.len();
        }
        Ok(s)
    }

    fn local_summary(&self) -> String {
        let n = self.obligations.len();
        let c = &self.counts;
        if c.passed == n {
            return if n == 1 {
                "1 obligation passed.".into()
            } else {
                format!("All {n} obligations passed.")
            };
        }
        let mut parts = Vec::new();
        if self.verdict == Verdict::Passed {
            parts.push("All mandatory obligations passed.".to_string());
            if c.failed > 0 {
                let noun = if c.failed == 1 {
                    "obligation"
                } else {
                    "obligations"
                };
                parts.push(format!("{} optional {noun} failed.", c.failed));
            }
            if c.needs_evidence > 0 {
                let phrase = if c.needs_evidence == 1 {
                    "obligation needs"
                } else {
                    "obligations need"
                };
                parts.push(format!("{} optional {phrase} evidence.", c.needs_evidence));
            }
            return parts.join(" ");
        }
        let noun = if n == 1 { "obligation" } else { "obligations" };
        if c.failed > 0 {
            parts.push(format!("{} of {n} {noun} failed.", c.failed));
        }
        if c.needs_evidence > 0 {
            let needs = if c.needs_evidence == 1 {
                "needs"
            } else {
                "need"
            };
            let of = if c.failed > 0 {
                String::new()
            } else {
                format!(" of {n} {noun}")
            };
            parts.push(format!("{}{of} {needs} evidence.", c.needs_evidence));
        }
        parts.join(" ")
    }
}

impl Row {
    fn local(o: &Obligation, status: State, value: Option<String>) -> Self {
        let source = Origin {
            kind: if o.decision_ref.is_some() {
                "decision".into()
            } else {
                o.origin.to_string()
            },
            id: o.decision_ref.clone(),
            title: None,
            revision: None,
            url: None,
        };
        Self {
            id: o.id.clone(),
            name: o.claim.clone(),
            status,
            result: status.result(),
            value,
            claim: Some(o.claim.clone()),
            falsifier: (!o.falsifier.is_empty()).then(|| o.falsifier.clone()),
            limitations: (!o.limitations.is_empty()).then(|| o.limitations.clone()),
            model_proof: None,
            model_proof_evidence_id: None,
            source: Some(source),
            evidence_url: None,
            mandatory: Some(o.mandatory),
            applicability: (o.applicability != "always").then(|| o.applicability.clone()),
            scope: (!o.scope.is_empty()).then(|| o.scope.clone()),
        }
    }

    fn import_model(&mut self, change: &Value) {
        let Some(check) = change["checks"].as_array().and_then(|checks| {
            checks.iter().find(|c| {
                c["requirementId"] == self.id && c["explanation"].as_str() == self.claim.as_deref()
            })
        }) else {
            return;
        };
        let Some(id) = check["modelProofEvidenceId"].as_i64().filter(|id| *id > 0) else {
            return;
        };
        let consistent = match self.status {
            State::Passed => {
                check["state"] == "passed"
                    && check["obligationState"] == "supported"
                    && matches!(check["decision"].as_str(), Some("accept" | "reject"))
            }
            State::Failed | State::Fixing => {
                check["state"] == "failed"
                    && check["obligationState"] == "contradicted"
                    && check["decision"] == "reject"
            }
            _ => false,
        };
        if !consistent
            || !check["evidenceIds"]
                .as_array()
                .is_some_and(|ids| ids.contains(&Value::from(id)))
            || !check["previousHead"].is_null()
            || !check["verdictStatus"].is_null()
            || check["mandatory"] != true
            || check["reportOnly"] != true
            || !check["checkedAt"].is_string()
            || !check["verdictId"].is_number()
            || !check["contractHash"].is_string()
        {
            return;
        }
        let Some(items) = check["evidence"].as_array() else {
            return;
        };
        let mut cited = items
            .iter()
            .filter(|e| !e["observation"]["model_proof"].is_null());
        let Some(e) = cited.next() else { return };
        if cited.next().is_some()
            || e["id"] != id
            || e["collection_status"] != "complete"
            || !(e["artifact_match"] == true || e["artifact_match"] == 1)
        {
            return;
        }
        let pin = &e["observation"]["model_proof"]["decision"];
        if self.source.as_ref().is_some_and(|s| {
            s.kind != "decision"
                || s.id.as_deref() != pin["id"].as_str()
                || s.revision.as_deref() != pin["revision"].as_str()
        }) {
            return;
        }
        if let Some(rule) = check["name"].as_str() {
            self.attach_model(rule, id, &e["observation"]);
        }
    }

    fn attach_model(&mut self, rule: &str, id: i64, obs: &Value) {
        let p = &obs["model_proof"];
        let example = &p["counterexample"];
        if p["scope"] != "model"
            || p["method"] != "decision-table-v1"
            || p["rule"] != rule
            || !obs["reason_code"].is_null()
            || self.mandatory != Some(true)
            || p["cases"].as_u64().unwrap_or(0) == 0
            || !p["model_digest"]
                .as_str()
                .and_then(|d| d.strip_prefix("sha256:"))
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            || [
                &p["decision"]["id"],
                &p["decision"]["revision"],
                &p["limits"],
                &p["assumptions"],
            ]
            .iter()
            .any(|v| {
                !v.as_str()
                    .is_some_and(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
            })
        {
            return;
        }
        let label = match self.status {
            State::Passed
                if obs["result"] == "pass"
                    && obs["exit_code"] == 0
                    && p["result"] == "verified"
                    && example.is_null() =>
            {
                "Model verified"
            }
            State::Failed | State::Fixing
                if obs["result"] == "fail"
                    && obs["exit_code"] == 1
                    && p["result"] == "counterexample"
                    && example["input"].is_object()
                    && example["expected"].is_object()
                    && example["actual"].is_object()
                    && example["expected"] != example["actual"] =>
            {
                "Counterexample"
            }
            _ => return,
        };
        self.value = Some(label.into());
        self.model_proof = Some(p.clone());
        self.model_proof_evidence_id = Some(id);
    }

    fn judged(j: &Judged, report: &Report) -> Self {
        let status = match j.state {
            ObligationState::Supported => State::Passed,
            ObligationState::Contradicted => State::Failed,
            ObligationState::Unknown | ObligationState::Inconclusive => State::NeedsEvidence,
        };
        let mut values = vec![];
        for e in j.evidence_ids.iter().filter_map(|id| report.evidence(*id)) {
            let o = &e.evidence.observation;
            let check = e.evidence.procedure_id.as_deref().unwrap_or_default();
            let result = o["result"].as_str().unwrap_or_default();
            let mut value = format!("#{} {check} {result}", e.id);
            if let Some(code) = o["exit_code"].as_i64() {
                value += &format!(" (exit {code})");
            }
            if let Some(reason) = o["note"].as_str() {
                value += &format!(" {reason}");
            }
            if let Some(from) = o["reused_from"].as_i64() {
                value += &format!(" (reuses #{from})");
            }
            let m = &o["measurement"];
            if let (Some(b), Some(c), Some(r), Some(n), Some(kind)) = (
                m["baseline_ms"].as_f64(),
                m["candidate_ms"].as_f64(),
                m["threshold_ratio"].as_f64(),
                m["samples"].as_u64(),
                m["provenance"].as_str(),
            ) {
                value += &format!(
                    " {b} ms baseline → {c} ms candidate · ratio ≤ {r} · {n} samples · {kind}"
                );
            }
            values.push(value);
        }
        let value = if values.is_empty() {
            "No evidence yet".into()
        } else {
            values.join(", ")
        };
        let mut row = Self::local(&j.obligation, status, Some(value));
        if let [id] = j.evidence_ids.as_slice() {
            if let Some(e) = report.evidence(*id) {
                let evidence = &e.evidence;
                let proof = &evidence.observation["model_proof"];
                if evidence.artifact_match
                    && evidence.collection_status == "complete"
                    && j.obligation.kind.as_str() == "model"
                    && proof["decision"]["id"]
                        .as_str()
                        .zip(proof["decision"]["revision"].as_str())
                        .is_some_and(|(id, version)| {
                            j.obligation.decision_ref.as_deref() == Some(&format!("{id}@{version}"))
                        })
                {
                    row.attach_model(&j.obligation.id, *id, &evidence.observation);
                }
            }
        }
        row
    }
}
