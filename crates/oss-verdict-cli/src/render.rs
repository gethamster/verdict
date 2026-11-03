//! A verdict as Markdown: readable in a terminal, and rendered as-is by GitHub
//! job summaries, check runs and pull request comments. The JSON record stays
//! the source of truth; this is a view of it.

use crate::contract::ContractFile;
use crate::flow::Report;
use serde_json::Value;
use std::fmt::Write;

/// How a verdict is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// For people, terminals and GitHub.
    Markdown,
    /// The stored verdict record.
    Json,
    /// An in-toto Statement v1 with the verdict as its predicate.
    InToto,
}

pub fn output(c: &ContractFile, r: &Report, format: Format) -> String {
    let pretty =
        |v: &Value| serde_json::to_string_pretty(v).expect("a JSON value serializes") + "\n";
    match format {
        Format::Markdown => markdown(c, r),
        Format::Json => pretty(&r.verdict),
        Format::InToto => pretty(&crate::intoto::statement(c, r)),
    }
}

pub fn markdown(c: &ContractFile, r: &Report) -> String {
    let v = &r.verdict;
    let decision = v["decision"].as_str().unwrap_or("unknown");
    let mut s = String::new();
    let _ = writeln!(
        s,
        "## oss-verdict: {}",
        decision.to_uppercase().replace('_', " ")
    );
    let _ = writeln!(s);
    let _ = writeln!(s, "| | |\n|---|---|");
    let _ = writeln!(s, "| Contract | `{}` |", c.label());
    let _ = writeln!(
        s,
        "| Artifact | `{}` ({}) |",
        r.artifact.digest,
        r.artifact.kind.replace('_', " ")
    );
    let _ = writeln!(s, "| Environment | `{}` |", r.env);
    let _ = writeln!(
        s,
        "| Evaluator | `{}` |",
        v["evaluator_version"].as_str().unwrap_or("")
    );
    let _ = writeln!(s, "| Verdict | #{} |", v["id"]);
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "| Obligation | Mandatory | State | Evidence |\n|---|---|---|---|"
    );
    let empty = Vec::new();
    for row in v["obligations"].as_array().unwrap_or(&empty) {
        let id = row["obligation_id"].as_str().unwrap_or("");
        let spec = c.obligations.iter().find(|o| o.id == id);
        let claim = spec.map(|o| o.claim.as_str()).unwrap_or("");
        let mandatory = if spec.is_some_and(|o| o.mandatory) {
            "yes"
        } else {
            "no"
        };
        let ids: Vec<i64> = row["evidence_ids"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        let evidence = if ids.is_empty() {
            "none weighed".to_owned()
        } else {
            ids.iter()
                .map(|id| {
                    describe(
                        r.evidence.iter().find(|e| e["id"].as_i64() == Some(*id)),
                        *id,
                    )
                })
                .collect::<Vec<_>>()
                .join("<br>")
        };
        let _ = writeln!(
            s,
            "| `{id}`: {} | {mandatory} | {} | {evidence} |",
            cell(claim),
            row["state"].as_str().unwrap_or("")
        );
    }
    if let Some(next) = v["next_action"].as_str() {
        let _ = writeln!(s, "\nNext: {}", next.replace('_', " "));
    }
    if r.reused {
        let _ = writeln!(s, "\nThese files were already judged; nothing was rerun.");
    }
    s
}

fn describe(e: Option<&Value>, id: i64) -> String {
    let Some(e) = e else {
        return format!("#{id}");
    };
    let o = &e["observation"];
    let mut d = format!(
        "#{id} `{}` {}",
        e["procedure_id"].as_str().unwrap_or("?"),
        o["result"].as_str().unwrap_or("?")
    );
    let mut parts = Vec::new();
    if let Some(code) = o["exit_code"].as_i64() {
        parts.push(format!("exit {code}"));
    }
    if let Some(ms) = o["duration_ms"].as_u64() {
        parts.push(format!("{ms} ms"));
    }
    if let Some(note) = o["note"].as_str() {
        parts.push(note.to_owned());
    }
    if !parts.is_empty() {
        let _ = write!(d, " ({})", parts.join(", "));
    }
    d
}

/// Text safe inside a Markdown table cell.
fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}
