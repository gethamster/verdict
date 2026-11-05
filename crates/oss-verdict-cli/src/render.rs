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

pub fn markdown(r: &Report) -> String {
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
    let _ = writeln!(
        s,
        "| Artifact | {} ({}) |",
        code(r.artifact.digest()),
        r.artifact.kind_name().replace('_', " ")
    );
    let _ = writeln!(s, "| Environment | {} |", code(&v.verdict.environment_id));
    let _ = writeln!(s, "| Evaluator | {} |", code(&v.verdict.evaluator_version));
    let _ = writeln!(s, "| Verdict | #{} |\n", v.id);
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
    if let Some(next) = &v.verdict.next_action {
        let _ = writeln!(s, "\nNext: {}", next.replace('_', " "));
    }
    for l in &v.verdict.limitations {
        let _ = writeln!(s, "\nLimitation: {}", cell(l));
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
pub fn thread_summary(s: &Value) -> String {
    let n = |k: &str| s[k].as_i64().unwrap_or(0);
    let models: Vec<&str> = s["models"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut out = format!(
        "## Traces: {}\n\n| | |\n|---|---|\n",
        cell(s["thread_id"].as_str().unwrap_or("?"))
    );
    out += &format!("| Spans | {} |\n", n("spans"));
    out += &format!(
        "| Model calls | {}{} |\n",
        n("model_calls"),
        if models.is_empty() {
            String::new()
        } else {
            format!(" ({})", cell(&models.join(", ")))
        }
    );
    out += &format!(
        "| Tokens | {} in, {} out, {} cached |\n",
        n("input_tokens"),
        n("output_tokens"),
        n("cached_tokens")
    );
    out += &format!("| Cost | ${:.4} |\n", s["cost_usd"].as_f64().unwrap_or(0.0));
    out += &format!(
        "| Corrections after acceptance | {} |\n",
        n("corrections_after_acceptance")
    );
    if let Some(checks) = s["checks"].as_array().filter(|c| !c.is_empty()) {
        out += "\n| Check | Contract | Result | Confidence |\n|---|---|---|---|\n";
        for c in checks {
            let text = |k: &str| cell(c[k].as_str().unwrap_or("-"));
            out += &format!(
                "| {} | {} | {} | {} |\n",
                text("check_id"),
                text("contract_id"),
                text("verdict"),
                c["confidence"]
                    .as_f64()
                    .map(|f| format!("{f}"))
                    .unwrap_or_else(|| "-".into())
            );
        }
    }
    if let Some(events) = s["events"].as_object().filter(|e| !e.is_empty()) {
        out += "\n| Event | Count |\n|---|---|\n";
        for (name, count) in events {
            out += &format!("| {} | {} |\n", cell(name), count);
        }
    }
    out
}

/// The Boomerang Rate (`GET /v1/metrics/boomerang-rate`) for people.
pub fn boomerang_rate(r: &Value) -> String {
    let n = |k: &str| r[k].as_i64().unwrap_or(0);
    let rate = match r["rate"].as_f64() {
        Some(f) => format!("{:.1}%", f * 100.0),
        None => "none yet".into(),
    };
    let mut out = format!(
        "## Boomerang Rate: {rate}\n\n| | |\n|---|---|\n\
         | Came back | {} of {} fully observed accepts |\n\
         | Still being observed | {} |\n\
         | Counting | the latest {}, watched for {} days |\n",
        n("boomerangs"),
        n("observed"),
        n("pending"),
        n("last"),
        n("window_days"),
    );
    if let Some(ids) = r["boomerang_verdict_ids"]
        .as_array()
        .filter(|a| !a.is_empty())
    {
        let ids: Vec<String> = ids.iter().map(|v| format!("#{v}")).collect();
        out += &format!("| Verdicts that came back | {} |\n", ids.join(", "));
    }
    out
}
