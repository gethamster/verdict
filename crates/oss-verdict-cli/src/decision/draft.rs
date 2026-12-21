use super::*;
use crate::contract::listed_path_problem;
use serde_json::json;

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum DraftFormat {
    Text,
    Json,
    Toml,
}

fn proposal(decision: &Decision, contract: Option<&ContractFile>) -> Value {
    let reference = decision.reference();
    let rows: Vec<_> = decision
        .rules
        .iter()
        .map(|r| {
            let candidates: Vec<_> = contract
                .iter()
                .flat_map(|c| &c.obligations)
                .filter(|o| {
                    o.claim == r.claim
                        || o.decision_ref.as_deref() == Some(&reference) && o.id == r.id
                })
                .map(|o| json!({"id":o.id, "claim":o.claim, "check":o.check}))
                .collect();
            let mut row = json!(r);
            row["decision_ref"] = json!(reference);
            row["matches"] = json!(candidates);
            row["falsifier"] = json!(r.falsifier());
            row["limitations"] = json!(LIMITS);
            row
        })
        .collect();
    json!({"decision":decision.pin(),"status":"proposed","obligations":rows})
}

pub(super) fn safe_path(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && listed_path_problem(s).is_none()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
}

fn path(p: &Path) -> Result<&str> {
    p.to_str().filter(|s| safe_path(s)).ok_or_else(|| {
        invalid("Use a project-relative path with letters, digits, dots, underscores or dashes.")
    })
}

fn next(decision: &Decision, source: &Path, model: &Path, old: &Path) -> Result<String> {
    let decision_path = path(source)?;
    let model_path = path(model)?;
    if model_path == decision_path || model == old || source == old {
        return Err(invalid("Use separate decision, model and contract files."));
    }
    // Read only. Generating a draft must not run any old or proposed check.
    Model::load(model)?;
    let text = std::fs::read_to_string(old)
        .map_err(|e| invalid(format!("Cannot read the contract. {e}")))?;
    let base = ContractFile::parse(&text).map_err(invalid)?;
    let mut doc: toml::Table = toml::from_str(&text).map_err(|e| invalid(e.to_string()))?;
    let version = base
        .version
        .checked_add(1)
        .ok_or_else(|| invalid("The contract version cannot increase."))?;
    doc.insert("version".into(), toml::Value::Integer(version.into()));
    // Authorship of the baseline does not transfer to a new proposal.
    doc.remove("author");
    // Preserve earlier obligations exactly. A duplicate ID needs explicit
    // reconciliation even when a human-readable sentence looks unchanged.
    for rule in &decision.rules {
        let id = &rule.id;
        let check_id = format!("prove-{id}");
        if base.obligations.iter().any(|o| &o.id == id)
            || base.checks.iter().any(|c| c.id == check_id)
        {
            return Err(invalid(format!("A requirement or check for {id} already exists. Review it before adding this rule.")));
        }
        let command = format!("verdict prove {decision_path} {model_path} --rule {id}");
        let check = json!({"id":check_id,"run":command,"expect":"Model verified","unavailable_exit":2,
            "files":[decision_path]});
        let obligation = json!({"id":id,"check":check_id,"claim":rule.claim,"kind":"model",
            "decision_ref":decision.reference(),"mandatory":true,"falsifier":rule.falsifier(),
            "limitations":LIMITS,"origin":"provisional_interpretation"});
        for (name, object) in [("check", check), ("obligation", obligation)] {
            doc.get_mut(name)
                .and_then(toml::Value::as_array_mut)
                .ok_or_else(|| invalid("The contract needs checks and obligations."))?
                .push(toml::Value::try_from(object).map_err(|e| invalid(e.to_string()))?);
        }
    }
    let text = toml::to_string_pretty(&doc).map_err(|e| invalid(e.to_string()))?;
    ContractFile::parse(&text).map_err(invalid)?;
    Ok(format!(
        "# Proposed revision. Review the decision, assumptions and checks before freezing.\n{text}"
    ))
}

pub(crate) fn derive(
    source: &Path,
    old: Option<&Path>,
    model: Option<&Path>,
    format: DraftFormat,
) -> Result<i32> {
    let (decision, _) = Decision::load(source)?;
    if matches!(format, DraftFormat::Toml) {
        let old = old.ok_or_else(|| invalid("Supply --contract to propose the next version."))?;
        let model = model.ok_or_else(|| invalid("Supply --model to bind the proposed checks."))?;
        print!("{}", next(&decision, source, model, old)?);
    } else {
        if let Some(model) = model {
            Model::load(model)?;
        }
        let contract = old.map(ContractFile::read).transpose()?;
        let result = proposal(&decision, contract.as_ref());
        if matches!(format, DraftFormat::Json) {
            println!("{result}");
        } else {
            println!("Proposed requirements for {}", decision.reference());
            for row in result["obligations"].as_array().unwrap() {
                println!(
                    "\n{}  {}",
                    row["id"].as_str().unwrap(),
                    row["claim"].as_str().unwrap()
                );
                println!("Fails if  {}", row["falsifier"].as_str().unwrap());
                for matched in row["matches"].as_array().unwrap() {
                    println!("Compare with  {}", matched["id"].as_str().unwrap());
                }
            }
            println!("\nReview the scope and each possible match before approval.");
        }
    }
    Ok(EXIT_ACCEPT)
}
