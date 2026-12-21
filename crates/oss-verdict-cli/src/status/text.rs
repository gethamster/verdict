//! Two views of the same status. The short view collapses passes. The
//! detailed one includes each source and the supplied evidence links.

use super::{Merge, Origin, Row, Run, State, Status, Verdict};
use std::fmt::Write;

impl Verdict {
    fn label(self) -> &'static str {
        match self {
            Self::Passed => "Passed",
            Self::Failed => "Failed",
            Self::NeedsEvidence => "Needs evidence",
            Self::Running => "Running",
            Self::NotRun => "Not run",
            Self::OutOfDate => "Out of date",
            Self::Error => "Error",
            Self::Unavailable => "Unavailable",
            Self::NoContract => "No contract",
            Self::MergedWithFailures => "Merged with failures",
        }
    }
}

impl State {
    fn heading(self) -> &'static str {
        match self {
            Self::Fixing => "FIXING",
            Self::Failed => "FAILED",
            Self::NeedsEvidence => "NEEDS EVIDENCE",
            Self::Running => "RUNNING",
            Self::NotRun => "NOT RUN",
            Self::Passed => "PASSED",
        }
    }
}

impl Status {
    pub(super) fn text(&self, full: bool) -> String {
        let label = if self.verdict == Verdict::NoContract
            && self.contract.as_ref().is_some_and(|c| !c.locked)
        {
            "Contract not frozen"
        } else {
            self.verdict.label()
        };
        let title = self
            .title
            .as_deref()
            .or_else(|| self.contract.as_ref()?.label.as_deref())
            .or_else(|| {
                self.obligations
                    .iter()
                    .filter_map(|o| o.source.as_ref())
                    .find(|s| s.kind == "ask")?
                    .title
                    .as_deref()
            });
        let heading = if self.scope == "release" {
            "Release evidence"
        } else {
            "Thread evidence"
        };
        let mut lines = vec![];
        if full {
            lines.push(heading.to_string());
            lines.push(format!("Verdict {label}"));
            lines.push(self.summary.clone());
            self.context(&mut lines);
        } else {
            lines.push(title.unwrap_or(heading).to_owned());
            lines.push(
                match self.next.as_deref() {
                    Some("chief_sent_back") => "In progress",
                    Some("needs_you") => "Needs you",
                    _ => label,
                }
                .to_string(),
            );
            lines.push(self.note(true).unwrap_or_else(|| self.summary.clone()));
        }
        let show_results = !matches!(
            self.verdict,
            Verdict::Error | Verdict::Unavailable | Verdict::NoContract
        );
        if self
            .contract
            .as_ref()
            .is_some_and(|c| c.historical == Some(true))
        {
            let note = match self.previous_result.as_deref() {
                Some("passed" | "accept") => "Previous result  Passed",
                Some("failed" | "reject") => "Previous result  Failed",
                Some("pending" | "gather_evidence") => "Previous result  Pending",
                _ => "These checks apply to a previous revision.",
            };
            lines.push(note.into());
        }
        for report in &self.behavior {
            lines.push(format!(
                "Behavior   {} changed   {} unchanged   {} unresolved",
                report.changed,
                report.unchanged,
                report.unresolved.len()
            ));
            if report.limit_reached == Some(true) {
                lines.push("Input limit reached. Some variations were not tested.".into());
            }
            if !report.proposals.is_empty() {
                lines.push(format!(
                    "Review the expected result for {} {}.",
                    report.proposals.len(),
                    if report.proposals.len() == 1 {
                        "input"
                    } else {
                        "inputs"
                    }
                ));
            }
            if full {
                for d in &report.differences {
                    lines.push(format!(
                        "  Input   {}\n  Before  {}\n  After   {}",
                        d.input,
                        serde_json::json!(d.before),
                        serde_json::json!(d.after)
                    ));
                }
                for u in &report.unresolved {
                    let reason = match u.reason.as_str() {
                        "only_after" => "No earlier result",
                        "only_before" => "No new result",
                        _ => "Missing or inconsistent results",
                    };
                    lines.push(format!("  Unresolved  {}  {reason}", u.input));
                }
            }
        }
        if show_results {
            self.groups(&mut lines, full);
        }
        if full {
            if self.has_failure_output {
                lines.push(format!("For captured failure output, run {} show with the same contract and store settings.",crate::command::name()));
            }
            self.screenshots(&mut lines);
            if let Some(run) = self.run.as_ref().filter(|run| {
                show_results
                    && (run.commit.is_some()
                        || run.artifact_digest.is_some()
                        || run.ran_at.is_some())
            }) {
                lines.push(run.checked(self.verdict == Verdict::Running));
            }
        }
        if let Some(mode) = &self.mode {
            let mut line = format!("Verdict is set to {}.", mode.setting.replace('_', "-"));
            if full {
                if let Some(url) = &mode.settings_url {
                    line += &format!(" Manage: {url}");
                }
            } else {
                lines.push(String::new());
            }
            lines.push(line);
        }
        if full && !self.actions.is_empty() {
            lines.extend([
                String::new(),
                "PROPOSED ACTIONS".into(),
                "These commands are unavailable in this CLI.".into(),
            ]);
            for action in &self.actions {
                let cmd = match action.as_str() {
                    "try_again" => "refresh".to_owned(),
                    "revise_contract" => "revise \"<what to change>\"".to_owned(),
                    other => {
                        let Some(id) = other.strip_prefix("request_evidence:") else {
                            continue;
                        };
                        if !id
                            .chars()
                            .all(|c| c.is_alphanumeric() || "-_:./".contains(c))
                            || !self.obligations.iter().any(|r| r.id == id)
                        {
                            continue;
                        }
                        format!("request {id}")
                    }
                };
                lines.push(format!("  verdict {cmd}  (proposed)"));
            }
        }
        // Contract data and snapshots may contain newlines or terminal escapes.
        let lines = lines
            .into_iter()
            .map(|s| s.replace(char::is_control, " "))
            .collect::<Vec<_>>();
        lines.join("\n").trim_end().to_owned() + "\n"
    }

    fn note(&self, compact: bool) -> Option<String> {
        let c = &self.counts;
        let failed = |n| if n == 1 { "obligation" } else { "obligations" };
        Some(match self.next.as_deref()? {
            "chief_sent_back" => {
                let mut line = format!("Chief sent {} failed {}", c.fixing, failed(c.fixing));
                if compact {
                    line += " back to the thread";
                }
                match c.needs_evidence {
                    0 => {}
                    1 => line += " and 1 that needs evidence",
                    n => line += &format!(" and {n} that need evidence"),
                }
                if !compact {
                    line += " back to the thread";
                }
                line.push('.');
                if matches!(self.merge, Some(Merge::Pending { allowed: false, .. })) {
                    line += " Merge waits for the contract to pass.";
                }
                line
            }
            "needs_you" => format!(
                "{} {}. Chief needs your decision.",
                c.failed,
                failed(c.failed)
            ),
            "follow_up_thread" => format!(
                "Chief opened a follow-up thread for {} {}.",
                c.failed,
                failed(c.failed)
            ),
            _ => return None,
        })
    }

    fn context(&self, lines: &mut Vec<String>) {
        if let Some(next) = &self.next {
            let mut line = format!("Next: {next}.");
            if let Some(note) = self.note(false) {
                line += &format!(" {note}");
            }
            lines.push(line);
        }
        match &self.merge {
            Some(Merge::Pending {
                allowed: true,
                fixes_running: n,
                on_merge: Some(action),
            }) if *n > 0 && action == "chief_stops_fixes_and_opens_follow_up_thread" => {
                let noun = if *n == 1 { "fix" } else { "fixes" };
                lines.push(format!("{n} {noun} still running. If you merge now, Chief stops them and opens a follow-up thread."));
            }
            Some(Merge::Done {
                merged: true,
                follow_up_thread: Some(thread),
            }) => {
                if let Some(url) = &thread.url {
                    lines.push(format!("Follow-up thread: {url}"));
                }
            }
            _ => {}
        }
        if let Some(c) = &self.contract {
            if let Some(label) = &c.label {
                lines.push(format!("Contract: {label}"));
            }
            if let Some(author) = &c.declared_author {
                lines.push(format!("Declared author: {author}"));
            }
            if let Some(author) = &c.written_by {
                let author = if author == "chief" {
                    "Chief"
                } else {
                    author.as_str()
                };
                let mut line = format!("Contract written by {author}.");
                if c.locked {
                    line += " The thread cannot change the contract.";
                }
                lines.push(line);
            } else if c.locked {
                lines.push("This contract version is frozen.".into());
            }
        }
        lines.push(String::new());
    }

    fn groups(&self, lines: &mut Vec<String>, full: bool) {
        if !full && !self.obligations.is_empty() {
            lines.push(String::new());
        }
        let width = self
            .obligations
            .iter()
            .filter(|r| r.status != State::Passed)
            .map(|r| r.name.chars().count())
            .max()
            .unwrap_or(0)
            .min(48);
        for group in self.obligations.chunk_by(|a, b| a.status == b.status) {
            let status = group[0].status;
            lines.push(format!("{} ({})", status.heading(), group.len()));
            if !full && status == State::Passed {
                continue;
            }
            for row in group {
                row.write(lines, full, width);
            }
            if full {
                lines.push(String::new());
            }
        }
    }

    fn screenshots(&self, lines: &mut Vec<String>) {
        if self.screenshots.is_empty() {
            return;
        }
        lines.push(format!("SCREENSHOTS ({})", self.screenshots.len()));
        for shot in &self.screenshots {
            let prefix = match shot.side.as_deref() {
                Some("before") => "Before: ",
                Some("after") => "After: ",
                _ => "",
            };
            let revision = match (shot.status.as_str(), shot.binding.as_deref()) {
                ("out_of_date", Some("previous")) => "[Previous] [Out of date]",
                ("out_of_date", Some("unbound")) => "[Unbound] [Out of date]",
                ("out_of_date", _) => "[Out of date]",
                (_, Some("current")) => "[Current]",
                (_, Some("previous")) => "[Previous]",
                (_, Some("unbound")) => "[Unbound]",
                _ => "[Unknown revision]",
            };
            let caption = shot.caption.as_deref().unwrap_or("Screenshot");
            lines.push(format!("  {prefix}{caption} {revision}"));
        }
        lines.push(String::new());
    }
}

impl Row {
    fn model_details(&self, lines: &mut Vec<String>, full: bool) {
        let Some(proof) = &self.model_proof else {
            return;
        };
        if let Some(example) = proof.get("counterexample") {
            lines.push(format!("    Input     {}", example["input"]));
            lines.push(format!("    Expected  {}", example["expected"]));
            lines.push(format!("    Actual    {}", example["actual"]));
        }
        if full {
            lines.push(format!(
                "    Assumes   {}",
                proof["assumptions"].as_str().unwrap_or_default()
            ));
            lines.push(format!(
                "    Model     {}",
                proof["model_digest"].as_str().unwrap_or_default()
            ));
        }
    }

    fn write(&self, lines: &mut Vec<String>, full: bool, width: usize) {
        let optional = if self.mandatory == Some(false) {
            " (optional)"
        } else {
            ""
        };
        if !full {
            lines.push(match &self.value {
                Some(value) => format!("  {:width$}    {value}{optional}", self.name),
                None => format!("  {}{optional}", self.name),
            });
            self.model_details(lines, false);
            return;
        }
        lines.push(format!("  {}{optional}", self.name));
        if let Some(falsifier) = &self.falsifier {
            lines.push(format!("    Fails if  {falsifier}"));
        }
        if let Some(limits) = &self.limitations {
            lines.push(format!("    Limits    {limits}"));
        }
        if let Some(applies) = &self.applicability {
            lines.push(format!("    Applies to: {applies}"));
        }
        if let Some(scope) = &self.scope {
            lines.push(format!("    Scope: {scope}"));
        }
        if let Some(v) = &self.value {
            lines.push(format!("    {v}"));
        }
        self.model_details(lines, true);
        if let Some(origin) = &self.source {
            lines.push(format!("    {}", origin.description()));
        }
        if matches!(self.status, State::Failed | State::NeedsEvidence) {
            if let Some(url) = &self.evidence_url {
                lines.push(format!("    Evidence: {url}"));
            }
        }
    }
}

impl Origin {
    fn description(&self) -> String {
        let kind = match self.kind.as_str() {
            "ask" | "explicit_user_requirement" => "the request",
            "rule" | "policy_default" => "a rule",
            "decision" => "a decision",
            "provisional_interpretation" => "a provisional interpretation",
            other => other,
        };
        match self.title.as_ref().or(self.id.as_ref()) {
            Some(title) => format!("Comes from {kind}: {title}"),
            None => format!("Comes from {kind}"),
        }
    }
}

fn short_commit(id: &str) -> &str {
    if matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit()) {
        &id[..7]
    } else {
        id
    }
}

impl Run {
    fn checked(&self, running: bool) -> String {
        let mut s = if running { "Checking" } else { "Checked" }.to_owned();
        if let Some(commit) = &self.commit {
            let _ = write!(s, " {}", short_commit(commit));
            if let Some(head) = self.current_commit.as_ref().filter(|h| *h != commit) {
                let _ = write!(s, " (now {})", short_commit(head));
            }
        } else if let Some(digest) = &self.artifact_digest {
            let _ = write!(s, " {digest}");
        }
        if let Some(env) = &self.environment_id {
            let _ = write!(s, " in {env}");
        }
        if let Some(time) = &self.ran_at {
            if let Ok(date) = chrono::DateTime::parse_from_rfc3339(time) {
                let _ = write!(s, " at {}", date.format("%-I:%M %p %:z"));
            } else {
                let _ = write!(s, " at {time}");
            }
        }
        s
    }
}
