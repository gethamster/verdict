//! A deliberately small proof domain. Statements about a decision table are
//! distinct from observations about a program that might implement that table.

mod draft;

use crate::contract::{Check, ContractFile};
use crate::{Error, Result, EXIT_ACCEPT, EXIT_REJECT, EXIT_UNDECIDED};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

pub(crate) use draft::{derive, DraftFormat};

const MAX_RULES: usize = 128;
const MAX_BYTES: u64 = 1_048_576;
const ASSUMPTIONS: &str = "Inputs are JSON objects. Conditions compare exact field values. The first matching row selects a constant output. Otherwise the default applies.";
const LIMITS: &str = "This checks the decision table only. Check the application separately.";

fn invalid(reason: impl Into<String>) -> Error {
    Error::Usage(reason.into())
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
struct Fields(BTreeMap<String, Value>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Fields;
            fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                fmt.write_str("a JSON object with unique fields and scalar values")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Fields, A::Error> {
                use serde::de::Error as _;
                let mut fields = BTreeMap::new();
                while let Some((name, value)) = map.next_entry::<String, Value>()? {
                    if name.is_empty()
                        || name.len() > 128
                        || name.chars().any(char::is_control)
                        || fields.len() >= 32
                    {
                        return Err(A::Error::custom("Use up to 32 named fields per object."));
                    }
                    let valid = match &value {
                        Value::Null | Value::Bool(_) => true,
                        Value::Number(n) => n.as_i64().is_some_and(|n| n.unsigned_abs() < 1 << 53),
                        Value::String(s) => s.len() <= 1024,
                        _ => false,
                    };
                    if !valid || fields.insert(name, value).is_some() {
                        return Err(A::Error::custom(
                            "Use unique fields with strings, safe integers, booleans or null.",
                        ));
                    }
                }
                Ok(Fields(fields))
            }
        }
        d.deserialize_map(Visitor)
    }
}

impl Fields {
    fn matches(&self, input: &Fields) -> bool {
        self.0.iter().all(|(k, v)| input.0.get(k) == Some(v))
    }
    fn union(&self, other: &Fields) -> Option<Fields> {
        if self
            .0
            .iter()
            .any(|(k, v)| other.0.get(k).is_some_and(|w| w != v))
        {
            return None;
        }
        let mut out = self.clone();
        out.0.extend(other.0.clone());
        Some(out)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    id: String,
    revision: String,
    standing: String,
    rules: Vec<Rule>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    id: String,
    claim: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    when: Option<Fields>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    expect: Option<Fields>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    if_output: Option<Fields>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    requires: Option<Fields>,
}

// An explicitly null condition must not silently turn into an absent one.
fn present<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Fields>, D::Error> {
    Fields::deserialize(d).map(Some)
}

impl Rule {
    fn validate(&self) -> bool {
        identifier(&self.id)
            && !self.claim.trim().is_empty()
            && self.claim.len() <= 2000
            && !self.claim.chars().any(char::is_control)
            && match (&self.when, &self.expect, &self.if_output, &self.requires) {
                (Some(_), Some(_), None, None) => true,
                (None, None, Some(output), Some(input)) => {
                    !output.0.is_empty() && !input.0.is_empty()
                }
                _ => false,
            }
    }

    // The least input satisfying the forward guard supplies a witness for
    // violations of an output prerequisite, including a missing field.
    fn conflicts(&self, other: &Self) -> bool {
        if let (Some(a), Some(b), Some(x), Some(y)) = (
            &self.if_output,
            &other.if_output,
            &self.requires,
            &other.requires,
        ) {
            // The narrower output must be reachable. Every input producing
            // it has to satisfy both prerequisites.
            return (a.matches(b) || b.matches(a)) && x.union(y).is_none();
        }
        match (
            &self.when,
            &self.expect,
            &other.when,
            &other.expect,
            &other.if_output,
            &other.requires,
        ) {
            (Some(a), Some(x), Some(b), Some(y), _, _) => a.union(b).is_some() && x != y,
            (Some(a), Some(x), _, _, Some(output), Some(required)) => {
                output.matches(x) && !required.matches(a)
            }
            _ => false,
        }
    }

    fn falsifier(&self) -> String {
        if let (Some(when), Some(expect)) = (&self.when, &self.expect) {
            format!(
                "For an input matching {}, the output differs from {}.",
                json!(when),
                json!(expect)
            )
        } else {
            format!(
                "The output matches {} but the input does not match {}.",
                json!(self.if_output),
                json!(self.requires)
            )
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    rules: Vec<Branch>,
    otherwise: Fields,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Branch {
    when: Fields,
    then: Fields,
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<(T, String)> {
    if !path.is_file() {
        return Err(invalid("Supply a regular JSON file."));
    }
    let file = std::fs::File::open(path)
        .map_err(|e| invalid(format!("Cannot open {}. {e}", path.display())))?;
    let mut bytes = Vec::new();
    if !file.metadata().is_ok_and(|m| m.is_file())
        || file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 > MAX_BYTES
    {
        return Err(invalid("Use a regular JSON file no larger than 1 MiB."));
    }
    decode(path, &bytes)
}

fn decode<T: serde::de::DeserializeOwned>(path: &Path, bytes: &[u8]) -> Result<(T, String)> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid("Use a JSON file no larger than 1 MiB."));
    }
    // serde also accepts positional arrays for structs. Check the wire
    // shape, then decode the original bytes so duplicate keys still fail.
    let shape: Value = serde_json::from_slice(bytes).map_err(|e| invalid(e.to_string()))?;
    if !shape["rules"]
        .as_array()
        .is_some_and(|rows| rows.iter().all(Value::is_object))
    {
        return Err(invalid("Supply an object with an array of named rules."));
    }
    let data = serde_json::from_slice(bytes)
        .map_err(|e| invalid(format!("Cannot read {}. {e}", path.display())))?;
    Ok((
        data,
        format!("sha256:{}", hex::encode(Sha256::digest(bytes))),
    ))
}

impl Decision {
    fn load(path: &Path) -> Result<(Self, String)> {
        Self::checked(read::<Self>(path)?)
    }
    fn checked((decision, hash): (Self, String)) -> Result<(Self, String)> {
        if decision.standing != "accepted"
            || !identifier(&decision.id)
            || !identifier(&decision.revision)
        {
            return Err(invalid(
                "Use an accepted decision with an ID and a revision.",
            ));
        }
        if decision.rules.is_empty() || decision.rules.len() > MAX_RULES {
            return Err(invalid("Use 1 to 128 decision rules."));
        }
        let mut ids = BTreeSet::new();
        for (i, r) in decision.rules.iter().enumerate() {
            if !r.validate() || !ids.insert(&r.id) {
                return Err(invalid(format!("Check decision rule {}. Supply a unique ID, a claim and one pair of conditions.",i+1)));
            }
            if let Some(old) = decision.rules[..i]
                .iter()
                .find(|o| r.conflicts(o) || o.conflicts(r))
            {
                return Err(invalid(format!(
                    "Rules {} and {} conflict. Resolve the decision first.",
                    old.id, r.id
                )));
            }
        }
        Ok((decision, hash))
    }
    fn pin(&self) -> Value {
        json!({"id":self.id,"revision":self.revision})
    }
    fn reference(&self) -> String {
        format!("{}@{}", self.id, self.revision)
    }
}

impl Model {
    fn load(path: &Path) -> Result<(Self, String)> {
        Self::checked(read::<Self>(path)?)
    }
    fn checked((m, hash): (Self, String)) -> Result<(Self, String)> {
        if m.rules.len() > MAX_RULES {
            return Err(invalid("Use at most 128 model rows."));
        }
        Ok((m, hash))
    }
    fn output(&self, input: &Fields) -> &Fields {
        self.rules
            .iter()
            .find(|b| b.when.matches(input))
            .map_or(&self.otherwise, |b| &b.then)
    }
}

struct Proof {
    decision: Decision,
    decision_digest: String,
    model: Model,
    model_digest: String,
}

impl Proof {
    fn load(decision: &Path, model: &Path) -> Result<Self> {
        let (decision, decision_digest) = Decision::load(decision)?;
        let (model, model_digest) = Model::load(model)?;
        Ok(Self {
            decision,
            decision_digest,
            model,
            model_digest,
        })
    }

    // For an input reaching row i, retain just the fields required by the
    // claim and i. Removing fields cannot enable an earlier equality guard.
    // The reduced input reaches i with the same output. For the default no
    // row fields are needed. For output prerequisites, a violation (absent
    // or wrong value) persists under deletion. This covers arbitrary extra
    // keys without enumerating the Cartesian product or sampling inputs.
    fn verify(&self, r: &Rule) -> Value {
        let empty = Fields::default();
        let given = r.when.as_ref().unwrap_or(&empty);
        let mut reached = false;
        let mut cases = 0;
        let mut witness = None;
        for branch in self.model.rules.iter().map(|b| &b.when).chain([&empty]) {
            let Some(input) = given.union(branch) else {
                continue;
            };
            cases += 1;
            let actual = self.model.output(&input);
            let violated = match (&r.expect, &r.if_output, &r.requires) {
                (Some(want), _, _) => {
                    reached = true;
                    (actual != want).then(|| json!(want))
                }
                (_, Some(guard), Some(required)) if guard.matches(actual) => {
                    reached = true;
                    (!required.matches(&input)).then(|| json!({"requires":required}))
                }
                _ => None,
            };
            if let Some(expected) = violated {
                witness = Some(json!({"input":input,"expected":expected,"actual":actual}));
                break;
            }
        }
        let result = if witness.is_some() {
            "counterexample"
        } else if reached {
            "verified"
        } else {
            "inconclusive"
        };
        let mut record = json!({"scope":"model","method":"decision-table-v1","rule":r.id,"decision":self.decision.pin(),
            "decision_digest":self.decision_digest,"model_digest":self.model_digest,"cases":cases,
            "assumptions":ASSUMPTIONS,"limits":LIMITS,"result":result});
        if let Some(w) = witness {
            record["counterexample"] = w;
        }
        record
    }

    fn result(&self, rule: Option<&str>) -> Result<(Value, i32)> {
        let results: Vec<_> = self
            .decision
            .rules
            .iter()
            .filter(|r| rule.is_none_or(|id| id == r.id))
            .map(|r| self.verify(r))
            .collect();
        if results.is_empty() {
            return Err(invalid("The decision does not contain that rule."));
        }
        let failed = results.iter().find(|v| v["result"] == "counterexample");
        let open = results.iter().find(|v| v["result"] == "inconclusive");
        let code = if failed.is_some() {
            EXIT_REJECT
        } else if open.is_some() {
            EXIT_UNDECIDED
        } else {
            EXIT_ACCEPT
        };
        let mut out = failed.or(open).unwrap_or(&results[0]).clone();
        if rule.is_none() {
            out.as_object_mut().unwrap().remove("rule");
            out["cases"] = json!(results
                .iter()
                .filter_map(|r| r["cases"].as_u64())
                .sum::<u64>());
            out["rules"] = Value::Array(results);
        }
        Ok((out, code))
    }
}

pub(crate) fn prove(
    decision: &Path,
    model: &Path,
    rule: Option<&str>,
    json_output: bool,
) -> Result<i32> {
    let proof = Proof::load(decision, model)?;
    let (record, code) = proof.result(rule)?;
    if json_output {
        println!("{record}");
    } else {
        let results = record["rules"]
            .as_array()
            .map_or(std::slice::from_ref(&record), Vec::as_slice);
        for row in results {
            let id = row["rule"].as_str().unwrap_or_default();
            match row["result"].as_str() {
                Some("verified") => println!("Model verified  {id}"),
                Some("counterexample") => {
                    let c = &row["counterexample"];
                    println!(
                        "Counterexample  {id}\nInput     {}\nExpected  {}\nActual    {}",
                        c["input"], c["expected"], c["actual"]
                    );
                }
                _ => println!("No evidence     {id}  The model never selects this output."),
            }
        }
        println!("{LIMITS}");
    }
    Ok(code)
}

// The generated check is a reserved, non-shell operation. Run it in the
// trusted client so a repository-provided executable or printed success
// message cannot impersonate the verifier.
pub(crate) struct Checked {
    pub evidence: Value,
    duration_ms: u64,
}

impl Checked {
    pub fn outcome(&self) -> crate::check::Outcome {
        use crate::check::Outcome;
        let duration_ms = self.duration_ms;
        match self.evidence["result"].as_str() {
            Some("verified") => Outcome::Pass {
                duration_ms,
                measurement: None,
            },
            Some("counterexample") => Outcome::Fail {
                duration_ms,
                exit_code: Some(1),
                note: Some("The model violates the requirement.".into()),
                // Keep the complete witness once. Small witnesses also fit
                // in older clients' bounded failure output.
                output_tail: Some(self.evidence["counterexample"].to_string())
                    .filter(|s| s.len() <= 1024),
                measurement: None,
            },
            _ => Outcome::Unavailable {
                duration_ms,
                exit_code: 2,
                reason: "The model never selects the required output. Check reachability.",
            },
        }
    }
}

pub(crate) fn prepare(
    dir: &Path,
    artifact: &crate::artifact::Artifact,
    checks: &[&Check],
    obligations: &[oss_verdict_schema::obligation::Obligation],
) -> Result<BTreeMap<String, Checked>> {
    let mut verified = BTreeMap::new();
    let mut tables = BTreeMap::new();
    for c in checks {
        let Some(args) = c.run.strip_prefix("verdict prove ") else {
            continue;
        };
        let parts: Vec<_> = args.split_ascii_whitespace().collect();
        let [source, model, "--rule", id] = parts.as_slice() else {
            return Err(invalid(
                "Use verdict prove DECISION MODEL --rule ID in a check.",
            ));
        };
        let (source, model, id) = (*source, *model, *id);
        let bad = || {
            invalid(format!("Check {} must name one rule, the frozen decision and the tracked model. Generate it with verdict derive.",c.id))
        };
        if !draft::safe_path(source)
            || !draft::safe_path(model)
            || !identifier(id)
            || source == model
            || c.files != [source]
            || !c.inputs.is_empty()
            || c.measurement
            || c.unavailable_exit != Some(2)
            || c.expect.as_deref() != Some("Model verified")
        {
            return Err(bad());
        }
        let started = std::time::Instant::now();
        if let std::collections::btree_map::Entry::Vacant(slot) = tables.entry((source, model)) {
            let hash = |name: &str| -> Result<String> {
                let entries = artifact.entries();
                let i = entries
                    .binary_search_by(|e| e.path.as_str().cmp(name))
                    .map_err(|_| bad())?;
                let f = &entries[i];
                if !matches!(f.mode, "100644" | "100755") {
                    return Err(bad());
                }
                Ok(format!("sha256:{}", f.sha256.as_deref().ok_or_else(bad)?))
            };
            let decision_hash = hash(source)?;
            let model_hash = hash(model)?;
            // A historical report can refer to a different work tree. Use
            // committed bytes only when they match the judged manifest.
            let live = Proof::load(&dir.join(source), &dir.join(model));
            let proof = match live {
                Ok(p) if p.decision_digest == decision_hash && p.model_digest == model_hash => p,
                other => {
                    let Some(commit) = artifact.commit() else {
                        return Err(other.err().unwrap_or_else(bad));
                    };
                    let blob = |path: &str| {
                        crate::artifact::file_in_tree(dir, commit, commit, Path::new(path))
                    };
                    let (decision, decision_digest) =
                        Decision::checked(decode(Path::new(source), blob(source)?.as_bytes())?)?;
                    let (model, model_digest) =
                        Model::checked(decode(Path::new(model), blob(model)?.as_bytes())?)?;
                    Proof {
                        decision,
                        decision_digest,
                        model,
                        model_digest,
                    }
                }
            };
            if proof.decision_digest != decision_hash || proof.model_digest != model_hash {
                return Err(invalid(
                    "The decision or model changed during verification.",
                ));
            }
            slot.insert(proof);
        }
        let proof = &tables[&(source, model)];
        let r = proof
            .decision
            .rules
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(bad)?;
        let mut linked = obligations
            .iter()
            .filter(|o| o.evidence_requirement.producer == c.id);
        let o = linked.next().ok_or_else(bad)?;
        if linked.next().is_some()
            || !o.mandatory
            || o.id != id
            || o.claim != r.claim
            || o.falsifier != r.falsifier()
            || o.decision_ref.as_deref() != Some(&proof.decision.reference())
            || o.kind.as_str() != "model"
        {
            return Err(bad());
        }
        let evidence = proof.verify(r);
        verified.insert(
            c.id.clone(),
            Checked {
                evidence,
                duration_ms: started.elapsed().as_millis() as u64,
            },
        );
    }
    Ok(verified)
}
#[cfg(test)]
mod tests {
    use super::*;

    // Independent finite oracle. An absent key, a null and each boolean
    // cover all equality classes for this family of decision tables.
    fn input(x: usize) -> Fields {
        let mut fields = BTreeMap::new();
        for (k, i) in [("a", x % 4), ("b", x / 4)] {
            if i != 0 {
                fields.insert(
                    k.to_string(),
                    [json!(null), json!(true), json!(false)][i - 1].clone(),
                );
            }
        }
        Fields(fields)
    }

    #[test]
    fn symbolic_results_agree_with_exhaustive_inputs_including_shadowed_rows() {
        let selected = input(2);
        let rejected = input(3);
        let decision: Decision = serde_json::from_value(json!({
            "id":"choice","standing":"accepted","revision":"v1","rules":[
                {"id":"guard","claim":"Only if b.","if_output":{"a":true},"requires":{"b":true}},
                {"id":"forward","claim":"Choose if b.","when":{"b":true},"expect":{"a":true}}
            ]
        }))
        .unwrap();
        let mut proof = Proof {
            decision,
            decision_digest: String::new(),
            model_digest: String::new(),
            model: Model {
                rules: vec![],
                otherwise: rejected.clone(),
            },
        };
        for first in 0..16 {
            for last in 0..16 {
                for mask in 0..8 {
                    let out = |n: i32| {
                        if mask & n == 0 {
                            rejected.clone()
                        } else {
                            selected.clone()
                        }
                    };
                    proof.model = Model {
                        rules: vec![
                            Branch {
                                when: input(first),
                                then: out(1),
                            },
                            Branch {
                                when: input(last),
                                then: out(2),
                            },
                        ],
                        otherwise: out(4),
                    };
                    for (i, rule) in proof.decision.rules.iter().enumerate() {
                        let mut applicable = false;
                        let mut violated = false;
                        for x in (0..16).map(input) {
                            let allowed = x.0.get("b") == Some(&json!(true));
                            let chosen = proof.model.output(&x) == &selected;
                            applicable |= if i == 0 { chosen } else { allowed };
                            violated |= if i == 0 {
                                chosen && !allowed
                            } else {
                                allowed && !chosen
                            };
                        }
                        let record = proof.verify(rule);
                        assert_eq!(
                            record["result"],
                            if violated {
                                "counterexample"
                            } else if applicable {
                                "verified"
                            } else {
                                "inconclusive"
                            }
                        );
                        if violated {
                            let witness: Fields =
                                serde_json::from_value(record["counterexample"]["input"].clone())
                                    .unwrap();
                            let allowed = witness.0.get("b") == Some(&json!(true));
                            let chosen = proof.model.output(&witness) == &selected;
                            assert!(if i == 0 {
                                chosen && !allowed
                            } else {
                                allowed && !chosen
                            });
                        }
                    }
                }
            }
        }
    }
}
