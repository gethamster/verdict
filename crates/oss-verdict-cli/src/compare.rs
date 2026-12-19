//! Compare observed behavior. No verdict or authorization is implied.
pub(crate) mod discovery;

use crate::{check, Error, Result};
use oss_verdict_schema::jcs::{canonicalize, parse_strict};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;

const LIMIT: u64 = 16 * 1024 * 1024;
type Fields = BTreeMap<String, Value>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capture {
    artifact: String,
    adapter: String,
    environment: String,
    cases: Vec<Case>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    input: Value,
    observations: Vec<Fields>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    input: Value,
    output: Fields,
}

fn invalid(e: impl std::fmt::Display) -> Error {
    Error::Usage(format!("invalid comparison data: {e}"))
}

// The canonical form matches objects with different key orders. Reject
// values outside the exact integer range rather than merge distinct inputs.
fn validate(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.as_i64().is_some_and(|i| i.unsigned_abs() < 1_u64 << 53),
        Value::Array(xs) => xs.iter().all(validate),
        Value::Object(m) => m.values().all(validate),
        _ => true,
    }
}

fn decode(bytes: &[u8]) -> Result<Value> {
    if bytes.len() as u64 > LIMIT {
        return Err(invalid("more than 16 MiB"));
    }
    let v = parse_strict(bytes).map_err(invalid)?;
    if !validate(&v) {
        return Err(invalid(
            "use exact integers between -9007199254740991 and 9007199254740991",
        ));
    }
    Ok(v)
}

// Derived struct deserializers also accept positional arrays. Only the
// record boundaries require named fields. An input can itself be an array.
fn records(value: &Value, name: &str) -> Result<()> {
    if !value
        .as_array()
        .is_some_and(|rows| rows.iter().all(Value::is_object))
    {
        return Err(invalid(format!("{name} must be an array of objects")));
    }
    Ok(())
}

fn saved(path: &Path) -> Result<Capture> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| Error::Local(format!("reading {}: {e}", path.display())))?;
    let data = decode(&bytes)?;
    let cases = data
        .get("cases")
        .ok_or_else(|| invalid("expected an object with cases"))?;
    records(cases, "cases")?;
    let c: Capture = serde_json::from_value(data).map_err(invalid)?;
    if [&c.artifact, &c.adapter, &c.environment]
        .iter()
        .any(|s| s.trim().is_empty())
    {
        return Err(invalid("supply the artifact, adapter and environment"));
    }
    Ok(c)
}

impl Case {
    fn key(&self) -> Result<String> {
        canonicalize(&self.input).map_err(invalid)
    }
    fn stable(&self) -> Option<&Fields> {
        let first = self.observations.first()?;
        (self.observations.len() >= 2
            && !first.is_empty()
            && self.observations.iter().all(|v| v == first))
        .then_some(first)
    }
}
type Cases = BTreeMap<String, Case>;
fn index(items: Vec<Case>) -> Result<Cases> {
    let mut cases = Cases::new();
    for item in items {
        if cases.insert(item.key()?, item).is_some() {
            return Err(invalid("duplicate input"));
        }
    }
    Ok(cases)
}

/// A probe receives one subject as an argument. Its case list can come
/// from a corpus, a generator, or a replay. No shell is involved.
async fn sample(program: &Path, subject: &Path) -> Result<Cases> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.arg(subject)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    check::isolate(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Local(format!("starting probe {}: {e}", program.display())))?;
    let _group =
        check::Group::new(&child).map_err(|e| Error::Local(format!("isolating probe: {e}")))?;
    let mut bytes = Vec::new();
    let mut reader = child.stdout.take().expect("piped").take(LIMIT + 1);
    let result = tokio::time::timeout(Duration::from_secs(60), async {
        reader.read_to_end(&mut bytes).await?;
        if bytes.len() as u64 > LIMIT {
            return Err(std::io::Error::other("probe output exceeds 16 MiB"));
        }
        child.wait().await
    })
    .await
    .map_err(|_| Error::Local("the probe timed out after 60 seconds".into()))?
    .map_err(|e| Error::Local(format!("reading probe output: {e}")))?;
    if !result.success() {
        return Err(Error::Local(format!(
            "the probe for {} ended with {result}",
            subject.display()
        )));
    }
    let data = decode(&bytes)?;
    records(&data, "probe output")?;
    let samples: Vec<Sample> = serde_json::from_value(data).map_err(invalid)?;
    index(
        samples
            .into_iter()
            .map(|s| Case {
                input: s.input,
                observations: vec![s.output],
            })
            .collect(),
    )
}

async fn probe(program: &Path, subject: &Path) -> Result<Cases> {
    let mut first = sample(program, subject).await?;
    for (k, c) in sample(program, subject).await? {
        match first.get_mut(&k) {
            Some(v) => v.observations.extend(c.observations),
            None => {
                first.insert(k, c);
            }
        }
    }
    Ok(first)
}

/// One comparison can have both differences and missing evidence.
#[derive(Serialize)]
pub struct Comparison {
    subjects: [String; 2],
    compared: usize,
    changed: usize,
    unchanged: usize,
    unresolved: Vec<Unresolved>,
    groups: Vec<Group>,
    differences: Vec<Difference>,
}

#[derive(Serialize)]
struct Unresolved {
    input: Value,
    reason: &'static str,
}
#[derive(Serialize)]
struct Difference {
    #[serde(skip_serializing_if = "Option::is_none")]
    variation: Option<String>,
    input: Value,
    before: Fields,
    after: Fields,
}
#[derive(Serialize)]
struct Group {
    fields: BTreeSet<String>,
    count: usize,
    example_index: usize,
}
pub async fn compare(before: &Path, after: &Path, program: Option<&Path>) -> Result<Comparison> {
    let (a, b, subjects) = if let Some(path) = program {
        let p = path
            .canonicalize()
            .map_err(|e| Error::Local(format!("opening probe {}: {e}", path.display())))?;
        (
            probe(&p, before).await?,
            probe(&p, after).await?,
            [before.display().to_string(), after.display().to_string()],
        )
    } else {
        let (a, b) = (saved(before)?, saved(after)?);
        if a.adapter != b.adapter || a.environment != b.environment {
            return Err(invalid("use the same adapter and environment"));
        }
        (index(a.cases)?, index(b.cases)?, [a.artifact, b.artifact])
    };
    diff(&a, &b, subjects)
}

fn diff(a: &Cases, b: &Cases, subjects: [String; 2]) -> Result<Comparison> {
    let keys: BTreeSet<_> = a.keys().chain(b.keys()).collect();
    if keys.is_empty() {
        return Err(invalid("no inputs"));
    }
    let mut unresolved = Vec::new();
    let mut differences = Vec::new();
    let mut groups: BTreeMap<BTreeSet<&str>, Vec<usize>> = BTreeMap::new();
    for k in &keys {
        let (old, new) = (a.get(*k), b.get(*k));
        let input = &old.or(new).expect("key from union").input;
        let (Some(before), Some(after)) = (old.and_then(Case::stable), new.and_then(Case::stable))
        else {
            let reason = match (old, new) {
                (None, _) => "only_after",
                (_, None) => "only_before",
                _ => "missing_or_inconsistent_output",
            };
            unresolved.push(Unresolved {
                input: input.clone(),
                reason,
            });
            continue;
        };
        if before == after {
            continue;
        }
        let changed: BTreeSet<_> = before
            .keys()
            .chain(after.keys())
            .filter(|field| before.get(*field) != after.get(*field))
            .map(String::as_str)
            .collect();
        let subset = |fields: &Fields| {
            fields
                .iter()
                .filter(|(k, _)| changed.contains(k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<Fields>()
        };
        groups
            .entry(changed.clone())
            .or_default()
            .push(differences.len());
        differences.push(Difference {
            variation: None,
            input: input.clone(),
            before: subset(before),
            after: subset(after),
        });
    }
    let groups = groups
        .into_iter()
        .map(|(fields, ids)| {
            let &example_index = ids
                .iter()
                .min_by_key(|&&id| input_size(&differences[id].input))
                .expect("nonempty group");
            Group {
                fields: fields.into_iter().map(str::to_string).collect(),
                count: ids.len(),
                example_index,
            }
        })
        .collect();
    let compared = keys.len() - unresolved.len();
    Ok(Comparison {
        subjects,
        compared,
        changed: differences.len(),
        unchanged: compared - differences.len(),
        unresolved,
        groups,
        differences,
    })
}

fn input_size(input: &Value) -> (usize, usize) {
    let n = input.to_string().len();
    (input.as_array().map_or(n, Vec::len), n)
}

// Keep the human summary bounded. JSON strings escape control characters.
fn preview<T: Serialize>(v: &T) -> String {
    let raw = serde_json::to_string(v).expect("JSON capture");
    if raw.chars().count() <= 144 {
        raw
    } else {
        raw.chars().take(143).chain(['…']).collect()
    }
}

impl Comparison {
    pub fn complete(&self) -> bool {
        self.unresolved.is_empty()
    }

    pub fn text(&self) -> String {
        let noun = |n| if n == 1 { "input" } else { "inputs" };
        let mut s = format!(
            "Compared {} {}. {} changed. {} unresolved.\n",
            self.compared,
            noun(self.compared),
            self.changed,
            self.unresolved.len()
        );
        // The JSON groups describe fields. The short report must also
        // distinguish different outcomes for the same field. Keep at most
        // five examples, even for high-cardinality output.
        let mut examples: Vec<(&Difference, usize)> = Vec::new();
        for diff in &self.differences {
            if let Some((sample, count)) = examples
                .iter_mut()
                .find(|(d, _)| d.before == diff.before && d.after == diff.after)
            {
                *count += 1;
                if input_size(&diff.input) < input_size(&sample.input) {
                    *sample = diff;
                }
            } else if examples.len() < 5 {
                examples.push((diff, 1));
            }
        }
        for &(sample, count) in &examples {
            let fields: BTreeSet<_> = sample.before.keys().chain(sample.after.keys()).collect();
            let _ = writeln!(
                s,
                "\nChanged fields  {}  ({} {})\nInput   {}\nBefore  {}\nAfter   {}",
                preview(&fields),
                count,
                noun(count),
                preview(&sample.input),
                preview(&sample.before),
                preview(&sample.after)
            );
        }
        for item in self.unresolved.iter().take(3) {
            let why = match item.reason {
                "only_after" => "only in the second version",
                "only_before" => "only in the first version",
                _ => "missing or inconsistent output",
            };
            let _ = writeln!(s, "Unresolved  {}  {why}", preview(&item.input));
        }
        if !self.complete() {
            s.push_str(
                "Use the same inputs in both versions. Keep inconsistent results unresolved.\n",
            );
        }
        if self.changed > 0 {
            s.push_str("Compare the changes with the requirements.\n");
        }
        if self.changed > examples.len() || self.unresolved.len() > 3 {
            s.push_str("Use --json to see all results.\n");
        }
        s
    }
}
