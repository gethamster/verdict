//! A verdict as Markdown: readable in a terminal, and rendered as-is by GitHub
//! job summaries, check runs and pull request comments. The JSON record stays
//! the source of truth; this is a view of it, built only from stored records.

use crate::flow::Report;
use oss_verdict_store::StoredEvidence;
use serde_json::Value;
use std::fmt::Write;

/// How a verdict is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    /// For people, terminals and GitHub.
    Markdown,
    /// The stored verdict record, exactly as the service returned it.
    Json,
    /// An unsigned in-toto Statement v1 about the judged files.
    InToto,
}

pub fn output(r: &Report, format: Format) -> String {
    let pretty =
        |v: &Value| serde_json::to_string_pretty(v).expect("a JSON value serializes") + "\n";
    match format {
        Format::Markdown => markdown(r),
        Format::Json => pretty(&r.record),
        Format::InToto => pretty(&crate::intoto::statement(r)),
    }
}

/// What `show` prints: [`output`], and in Markdown also the last lines kept
/// for each check that failed, under the obligations.
pub fn shown(r: &Report, format: Format) -> String {
    match format {
        Format::Markdown => markdown_with(r, true),
        _ => output(r, format),
    }
}

pub fn markdown(r: &Report) -> String {
    markdown_with(r, false)
}

fn markdown_with(r: &Report, tails: bool) -> String {
    let v = &r.verdict;
    let key = &r.contract.contract.key;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "## oss-verdict: {}\n",
        r.decision.as_str().to_uppercase().replace('_', " ")
    );
    let _ = writeln!(s, "| | |\n|---|---|");
    let _ = writeln!(
        s,
        "| Contract | {} |",
        code(&format!(
            "{}/{}/{} v{}",
            key.tenant, key.project, key.thread, key.version
        ))
    );
    let _ = writeln!(s, "| Artifact | {} (manifest) |", code(r.artifact.digest()));
    let _ = writeln!(s, "| Environment | {} |", code(&v.verdict.environment_id));
    let _ = writeln!(s, "| Evaluator | {} |", code(&v.verdict.evaluator_version));
    let _ = writeln!(s, "| Verdict | #{} |", v.id);
    // What did the work, when the run that made the verdict said.
    if let Some(l) = &r.labels {
        let number = |n: Option<f64>| n.map(|n| n.to_string());
        let by: Vec<String> = [
            ("model", l.model.clone()),
            ("harness", l.harness.clone()),
            ("kind", l.work.kind.clone()),
            ("cost_usd", number(l.work.cost_usd)),
            ("duration_secs", number(l.work.duration_secs)),
        ]
        .into_iter()
        .filter_map(|(name, label)| Some(format!("{name} {}", code(&label?))))
        .collect();
        let _ = writeln!(s, "| Attempt | {} |", by.join(", "));
    }
    // A verdict that was redone says so: which revision it is, the verdict
    // it replaced and why.
    if v.revision > 1 {
        let revised = v
            .revises
            .map_or_else(String::new, |id| format!(", redoing #{id}"));
        let reason = v
            .redo_reason
            .as_deref()
            .map_or_else(String::new, |why| format!(": {}", cell(why)));
        let _ = writeln!(s, "| Revision | {}{revised}{reason} |", v.revision);
    }
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "| Obligation | Mandatory | State | Evidence |\n|---|---|---|---|"
    );
    for j in &r.judged {
        let evidence = match j.evidence_ids.is_empty() {
            true => "none weighed".to_owned(),
            false => j
                .evidence_ids
                .iter()
                .map(|id| describe(*id, r.evidence(*id)))
                .collect::<Vec<_>>()
                .join("<br>"),
        };
        let _ = writeln!(
            s,
            "| {}: {} | {} | {} | {evidence} |",
            code(&j.obligation.id),
            cell(&j.obligation.claim),
            if j.obligation.mandatory { "yes" } else { "no" },
            j.state.as_str(),
        );
    }
    // This is an explanation of the frozen decision, never a second gate.
    let releases: Vec<_> = r
        .judged
        .iter()
        .filter(|j| j.obligation.applicability == "release")
        .collect();
    if !releases.is_empty() {
        let _ = writeln!(s, "\nRelease requirements");
        for j in releases {
            let scope = j.obligation.scope.trim();
            let label = if scope.is_empty() {
                String::new()
            } else {
                format!(" for {}", code(scope))
            };
            let _ = writeln!(
                s,
                "- {}{label} is {}.",
                code(&j.obligation.id),
                j.state.as_str()
            );
        }
        let general: Vec<_> = r
            .judged
            .iter()
            .filter(|j| j.obligation.mandatory && j.obligation.applicability == "always")
            .collect();
        if !general.is_empty() {
            let supported = general
                .iter()
                .filter(|j| j.state == oss_verdict_schema::verdict::ObligationState::Supported)
                .count();
            let _ = writeln!(
                s,
                "\nGeneral requirements supported: {supported} of {} mandatory.",
                general.len()
            );
        }
    }
    if tails {
        s += &output_tails(r);
    }
    if let Some(next) = &v.verdict.next_action {
        let _ = writeln!(s, "\nNext: {}", next.replace('_', " "));
    }
    for l in &v.verdict.limitations {
        let _ = writeln!(s, "\nLimitation: {}", cell(l));
    }
    s
}

/// The last lines kept for each failed check the verdict weighed, each
/// check once, in a fenced block.
fn output_tails(r: &Report) -> String {
    let mut s = String::new();
    let mut seen = std::collections::BTreeSet::new();
    for (e, tail) in r.failure_output() {
        let check = e.evidence.procedure_id.as_deref().unwrap_or("?");
        if !seen.insert(check) {
            continue;
        }
        // Longer than any run of backticks in the lines, so none ends it.
        let fence = "`".repeat(longest_run(tail, '`').max(2) + 1);
        let _ = writeln!(
            s,
            "\nThe last lines {} printed (#{}):\n\n{fence}text\n{tail}\n{fence}",
            code(check),
            e.id
        );
    }
    s
}

fn describe(id: i64, e: Option<&StoredEvidence>) -> String {
    let Some(e) = e else {
        return format!("#{id}");
    };
    let o = &e.evidence.observation;
    let mut d = format!(
        "#{id} {} {}",
        code(e.evidence.procedure_id.as_deref().unwrap_or("?")),
        o["result"].as_str().unwrap_or("?")
    );
    let mut parts = Vec::new();
    if let Some(c) = o["exit_code"].as_i64() {
        parts.push(format!("exit {c}"));
    }
    if let Some(ms) = o["duration_ms"].as_u64() {
        parts.push(format!("{ms} ms"));
    }
    if let Some(note) = o["note"].as_str() {
        parts.push(cell(note));
    }
    if let Some(from) = o["reused_from"].as_i64() {
        parts.push(format!("not run: reuses #{from}"));
    }
    if !parts.is_empty() {
        let _ = write!(d, " ({})", parts.join(", "));
    }
    d
}

/// Text as a Markdown code span that is also safe inside a table cell.
fn code(s: &str) -> String {
    let s = cell(s);
    let ticks = "`".repeat(longest_run(&s, '`') + 1);
    let pad = if s.starts_with('`') || s.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{ticks}{pad}{s}{pad}{ticks}")
}

fn longest_run(s: &str, c: char) -> usize {
    s.split(|x| x != c).map(str::len).max().unwrap_or(0)
}

/// Text safe inside a Markdown table cell.
fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// A thread's trace summary (`GET /v1/traces/threads/{thread}`) for people.
pub fn thread_summary(s: &oss_verdict_store::ThreadSummary) -> String {
    let mut out = format!(
        "## Traces: {}\n\n| | |\n|---|---|\n| Spans | {} |\n",
        cell(&s.thread_id),
        s.spans
    );
    let models = if s.models.is_empty() {
        String::new()
    } else {
        format!(" ({})", cell(&s.models.join(", ")))
    };
    out += &format!("| Model calls | {}{models} |\n", s.model_calls);
    out += &format!(
        "| Tokens | {} in, {} out, {} cached |\n",
        s.input_tokens, s.output_tokens, s.cached_tokens
    );
    let cost = s
        .cost_usd
        .map_or_else(|| "unknown".to_owned(), |c| format!("${c:.4}"));
    out += &format!("| Cost | {cost} |\n");
    out += &format!(
        "| Corrections after acceptance | {} |\n",
        s.corrections_after_acceptance
    );
    if !s.checks.is_empty() {
        out += "\n| Check | Contract | Result | Confidence |\n|---|---|---|---|\n";
        for c in &s.checks {
            let text = |v: &Option<String>| cell(v.as_deref().unwrap_or("-"));
            out += &format!(
                "| {} | {} | {} | {} |\n",
                cell(&c.check_id),
                text(&c.contract_id),
                text(&c.verdict),
                c.confidence
                    .map_or_else(|| "-".to_owned(), |f| f.to_string())
            );
        }
    }
    if !s.events.is_empty() {
        out += "\n| Event | Count |\n|---|---|\n";
        for (name, count) in &s.events {
            out += &format!("| {} | {count} |\n", cell(name));
        }
    }
    out
}

/// The attempts by label (`GET /v1/metrics/attempts`) for people.
pub fn attempts_by(r: &oss_verdict_server::outcomes::AttemptsBy) -> String {
    let by = r.by.as_str();
    let mut s = format!(
        "## Attempts by {by}, last {} days\n\n\
         | {by} | Attempts | Accepted | Rejected | Boomerangs | Cost (USD) | Duration (s) |\n\
         |---|---|---|---|---|---|---|\n",
        r.since_days
    );
    if r.groups.is_empty() {
        let _ = writeln!(s, "| none yet | 0 | 0 | 0 | 0 | 0 | 0 |");
    }
    for g in &r.groups {
        let _ = writeln!(
            s,
            "| {} | {} | {} | {} | {} | {} | {} |",
            code(&g.key),
            g.attempts,
            g.accepted,
            g.rejected,
            g.boomerangs,
            g.cost_usd,
            g.duration_secs
        );
    }
    s
}

fn elapsed(seconds: i64) -> String {
    let (count, unit) = match seconds {
        0..=59 => return "under a minute".into(),
        60..=3599 => (seconds / 60, "minute"),
        3600..=86399 => (seconds / 3600, "hour"),
        _ => (seconds / 86400, "day"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

fn ages(range: oss_verdict_server::outcomes::AgeRange) -> String {
    let first = elapsed(range.min);
    let last = elapsed(range.max);
    if first == last {
        first
    } else {
        format!("{first} to {last}")
    }
}

fn since_acceptance(s: &oss_verdict_server::outcomes::SoFar, last: i64) -> String {
    let mut out = if s.accepted == 1 && last == 1 {
        String::from("## Since acceptance (latest file set)\n\n")
    } else if s.accepted == last {
        format!("## Since acceptance (latest {last} file sets)\n\n")
    } else {
        String::from("## Since acceptance\n\n")
    };
    let (Some(rate), Some(coverage), Some(age)) = (s.rate, s.coverage, s.age_seconds) else {
        out.push_str("No accepted work yet.\n");
        return out;
    };
    let _ = writeln!(
        out,
        "Boomerang Rate  {:.1}%  ({} of {} with a reported correction)",
        rate * 100.,
        s.corrected,
        s.accepted
    );
    let _ = writeln!(out, "Time since acceptance  {}", ages(age));
    let _ = writeln!(
        out,
        "\nWithout a reported correction  {} of {}",
        s.accepted - s.corrected,
        s.accepted
    );
    let _ = writeln!(
        out,
        "Checked clean  {}    Unknown  {}    Follow-up coverage  {:.1}%",
        s.checked_clean,
        s.unknown,
        coverage * 100.
    );
    if let Some(span) = s.clean_after_seconds {
        let _ = writeln!(out, "Last clean check  {} after acceptance", ages(span));
    }
    if let Some(span) = s.corrected_after_seconds {
        let _ = writeln!(
            out,
            "First correction report  {} after acceptance",
            ages(span)
        );
    }
    if coverage == 0.0 {
        out.push_str("No follow-up evidence. Durability is unknown.\n");
    }
    if !s.boomerang_verdict_ids.is_empty() {
        let ids = s
            .boomerang_verdict_ids
            .iter()
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>();
        let _ = writeln!(out, "Verdicts with a correction  {}", ids.join(", "));
    }
    out
}

fn windowed_rate(r: &oss_verdict_server::outcomes::BoomerangRate) -> String {
    let rate = r
        .rate
        .map_or_else(|| "none yet".to_owned(), |f| format!("{:.1}%", f * 100.0));
    let days = if r.window_days == 1 { "day" } else { "days" };
    let mut out = format!(
        "## Boomerang Rate: {rate}\n\n| | |\n|---|---|\n\
         | Came back | {} of {} eligible file sets |\n\
         | Too recent | {} ({} already came back) |\n\
         | Counting | up to {} file sets, at least {} {days} old |\n",
        r.boomerangs, r.observed, r.pending, r.came_back, r.last, r.window_days,
    );
    if !r.boomerang_verdict_ids.is_empty() {
        let ids: Vec<String> = r
            .boomerang_verdict_ids
            .iter()
            .map(|v| format!("#{v}"))
            .collect();
        out += &format!("| Verdicts carrying a boomerang | {} |\n", ids.join(", "));
    }
    if let Some(f) = &r.follow_up {
        let period = if r.window_days == 0 {
            "to date".to_string()
        } else {
            format!("at {} {days}", r.window_days)
        };
        let _ = writeln!(out, "\nFollow-up {period}");
        if let (Some(coverage), Some(lo), Some(hi)) = (f.coverage, f.lower, f.upper) {
            let _ = writeln!(
                out,
                "Held: {}. Corrected: {}. Unknown: {}.",
                f.held, f.corrected, f.unknown
            );
            let _ = writeln!(out, "Follow-up coverage: {:.1}%.", coverage * 100.);
            if coverage == 0.0 {
                let _ = writeln!(out, "No follow-up evidence. Durability is unknown.");
            } else if f.unknown > 0 {
                let _ = writeln!(
                    out,
                    "Possible share that held: {:.1}% to {:.1}%.",
                    lo * 100.,
                    hi * 100.
                );
            }
        } else {
            out.push_str("No accepted work is old enough for this report.\n");
        }
    }
    out
}

/// The Boomerang Rate (`GET /v1/metrics/boomerang-rate`) for people.
pub fn boomerang_rate(r: &oss_verdict_server::outcomes::BoomerangRate) -> String {
    // Older services have no per-acceptance timing data. The zero-day
    // request still gives the right counts on those versions.
    let mut out = match (&r.so_far, r.window_days) {
        (Some(s), 0) => since_acceptance(s, r.last),
        _ => windowed_rate(r),
    };
    if let Some(h) = r
        .history
        .as_ref()
        .filter(|h| h.reports > 0 || r.window_days > 0)
    {
        let _ = writeln!(
            out,
            "\nCorrection history (all time, including replaced verdicts)\nReports: {} ({} manual, {} from traces). Distinct accepted verdicts with reports: {}.",
            h.reports, h.manual, h.trace, h.corrected_acceptances
        );
        if h.reports > 0 {
            out.push_str("A report alone does not demonstrate a fix.\n");
        }
    }
    if !r.traces_linked {
        out += "\nTrace linking is off here. Reports from other services still count.\n";
    }
    out
}
