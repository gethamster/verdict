//! Generate input examples, then use the ordinary comparison and stability rules.
//! A difference offers a choice. It is never a decision or a contract edit.
use super::{
    check, decode, diff, invalid, preview, Case, Cases, Comparison, Error, Fields, Result,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{ffi::OsString, io::Read, path::Path, process::Stdio, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const MAX_CASES: usize = 48;
const MAX_SEED: u64 = 16 * 1024;
const MAX_OUTPUT: u64 = 64 * 1024;

#[derive(Default)]
struct Inputs {
    cases: Cases,
    limited: bool,
}

impl Inputs {
    fn add(&mut self, input: Value) -> Result<()> {
        let c = Case {
            input,
            observations: vec![],
        };
        let key = c.key()?;
        if self.cases.contains_key(&key) {
            return Ok(());
        }
        if self.cases.len() == MAX_CASES {
            self.limited = true;
            return Ok(());
        }
        self.cases.insert(key, c);
        Ok(())
    }

    fn generate(seed: Option<&Value>) -> Result<Self> {
        let mut result = Self::default();
        let Some(original) = seed else {
            for input in [
                json!({}),
                json!([]),
                Value::Null,
                json!(false),
                json!(true),
                json!(0),
                json!(-1),
                json!(1),
                json!(""),
                json!("x"),
                json!(["x"]),
                json!(["x", "x"]),
            ] {
                result.add(input)?;
            }
            return Ok(result);
        };
        result.add(original.clone())?;
        // Try one meaningful edit at each leaf before spending the rest of
        // the budget on extra alternatives for early keys.
        for pass in 0..3 {
            result.walk(original, original, &mut String::new(), pass)?;
            if result.limited {
                break;
            }
        }
        Ok(result)
    }

    fn walk(&mut self, seed: &Value, node: &Value, path: &mut String, pass: u8) -> Result<()> {
        if self.limited {
            return Ok(());
        }
        let mut replace = |value: Value| -> Result<()> {
            if value == *node {
                return Ok(());
            }
            let mut example = seed.clone();
            *example
                .pointer_mut(path)
                .expect("path comes from the same seed") = value;
            self.add(example)
        };
        match (pass, node) {
            (0, Value::Bool(b)) => replace(json!(!b))?,
            (0, Value::Number(n)) => replace(json!(if n.as_i64() == Some(0) { 1 } else { 0 }))?,
            (0, Value::String(v)) => replace(json!(if v.is_empty() { "x" } else { "" }))?,
            (0, Value::Array(rows)) => {
                replace(json!([]))?;
                if let Some(first) = rows.first() {
                    replace(json!([first, first]))?;
                }
            }
            (1, Value::Object(fields)) => {
                for key in fields.keys() {
                    if self.limited {
                        break;
                    }
                    let mut v = seed.clone();
                    v.pointer_mut(path)
                        .unwrap()
                        .as_object_mut()
                        .unwrap()
                        .remove(key);
                    self.add(v)?;
                }
            }
            (1, Value::Array(items)) => {
                for i in 0..items.len().min(MAX_CASES) {
                    if self.limited {
                        break;
                    }
                    let mut v = seed.clone();
                    v.pointer_mut(path)
                        .unwrap()
                        .as_array_mut()
                        .unwrap()
                        .remove(i);
                    self.add(v)?;
                }
                self.limited |= items.len() > MAX_CASES;
            }
            (2, _) => {
                replace(Value::Null)?;
                match node {
                    Value::String(_) => {
                        replace(json!(" "))?;
                        replace(json!("x"))?;
                    }
                    Value::Number(n) => {
                        for k in [-1, 0, 1] {
                            replace(json!(k))?;
                        }
                        if let Some(k) = n.as_i64() {
                            for adjacent in [k - 1, k + 1] {
                                if adjacent.unsigned_abs() < 1u64 << 53 {
                                    replace(json!(adjacent))?
                                }
                            }
                        }
                    }
                    Value::Null => {
                        replace(json!(""))?;
                        replace(json!([]))?;
                    }
                    Value::Object(_) => replace(json!({}))?,
                    Value::Array(items) => {
                        let mut reversed = items.clone();
                        reversed.reverse();
                        replace(Value::Array(reversed))?;
                    }
                    Value::Bool(_) => {}
                }
            }
            _ => {}
        }
        let len = path.len();
        match node {
            Value::Object(fields) => {
                for (key, child) in fields {
                    if self.limited {
                        break;
                    }
                    path.push('/');
                    path.push_str(&key.replace('~', "~0").replace('/', "~1"));
                    self.walk(seed, child, path, pass)?;
                    path.truncate(len);
                }
            }
            Value::Array(items) => {
                for (i, child) in items.iter().enumerate().take(MAX_CASES) {
                    if self.limited {
                        break;
                    }
                    path.push_str(&format!("/{i}"));
                    self.walk(seed, child, path, pass)?;
                    path.truncate(len);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

async fn observe(
    program: &Path,
    args: &[OsString],
    input: &[u8],
    capture_exit: bool,
) -> Result<Fields> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Keep the program's platform settings. Do not forward review
        // destinations or other project settings to the program under test.
        .env_clear()
        .envs(
            [
                "PATH",
                "HOME",
                "LANG",
                "TZ",
                "LC_ALL",
                "LC_CTYPE",
                "TMPDIR",
                "TEMP",
                "TMP",
                "SYSTEMROOT",
                "WINDIR",
                "PATHEXT",
                "USERPROFILE",
            ]
            .into_iter()
            .filter_map(|key| std::env::var_os(key).map(|v| (key, v))),
        )
        .kill_on_drop(true);
    check::isolate(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Local(format!("Cannot start {}. {e}", program.display())))?;
    let _group = check::Group::new(&child)
        .map_err(|e| Error::Local(format!("Cannot isolate program. {e}")))?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut stdout = child.stdout.take().expect("piped").take(MAX_OUTPUT + 1);
    let mut bytes = Vec::new();
    let status = tokio::time::timeout(Duration::from_secs(5), async {
        let write = async move {
            stdin.write_all(input).await?;
            stdin.shutdown().await
        };
        let read = async {
            stdout.read_to_end(&mut bytes).await?;
            if bytes.len() as u64 > MAX_OUTPUT {
                return Err(std::io::Error::other("output exceeds 64 KiB"));
            }
            child.wait().await
        };
        let (_, status) = tokio::try_join!(write, read)?;
        Ok::<_, std::io::Error>(status)
    })
    .await
    .map_err(|_| invalid("program did not finish within 5 seconds"))?
    .map_err(|e| invalid(format!("cannot exchange an example with the program. {e}")))?;
    let code = status
        .code()
        .ok_or_else(|| invalid("program stopped without an exit code"))?;
    if capture_exit {
        let stdout =
            String::from_utf8(bytes).map_err(|_| invalid("program output must be UTF-8"))?;
        return Ok(Fields::from([
            ("exit_code".into(), json!(code)),
            ("stdout".into(), Value::String(stdout)),
        ]));
    }
    if !status.success() {
        return Err(invalid(format!(
            "{} exited with code {code}. For expected exits, use --capture-exit.",
            program.display()
        )));
    }
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Fields::new());
    }
    let value = decode(&bytes).map_err(|_| {
        invalid("expected a JSON object from the program. For text, use --capture-exit.")
    })?;
    if !value.is_object() {
        return Err(invalid("expected a JSON object from the program"));
    }
    serde_json::from_value(value).map_err(invalid)
}

// Show the changed part of a large example. Keep the exact, replayable
// input in the structured report even when the text summary is short.
fn edit(original: &Value, input: &Value, path: &str) -> String {
    if let (Some(a), Some(b)) = (original.as_object(), input.as_object()) {
        let mut changed = a.iter().filter(|(k, v)| b.get(*k) != Some(*v));
        if let (Some((key, from)), None) = (changed.next(), changed.next()) {
            let field = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
            return match b.get(key) {
                Some(to) => edit(from, to, &field),
                None => format!("Omit {}", preview(&field)),
            };
        }
    }
    if let (Some(a), Some(b)) = (original.as_array(), input.as_array()) {
        if a.len() == b.len() {
            let mut changed = a.iter().zip(b).enumerate().filter(|(_, (l, r))| l != r);
            if let (Some((i, (l, r))), None) = (changed.next(), changed.next()) {
                return edit(l, r, &format!("{path}/{i}"));
            }
        }
    }
    if path.is_empty() {
        return preview(input);
    }
    format!("Set {} to {}", preview(&path), preview(input))
}

#[derive(Serialize)]
struct Proposal {
    example_index: usize,
    input: Value,
    before: Fields,
    after: Fields,
    variation: String,
    question: &'static str,
    approval_required: bool,
    // An omitted field is different from a field whose value is null.
    absent_before: Vec<String>,
    absent_after: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct Report {
    #[serde(flatten)]
    comparison: Comparison,
    proposals: Vec<Proposal>,
    limit_reached: bool,
}

impl Report {
    fn new(mut comparison: Comparison, limit_reached: bool, seed: Option<&Value>) -> Self {
        // Equal output pairs can have different causes. The contract author
        // must be able to consider each input separately.
        let mut proposals = Vec::new();
        for (i, d) in comparison.differences.iter_mut().enumerate() {
            let variation = seed.map_or_else(|| preview(&d.input), |v| edit(v, &d.input, ""));
            d.variation = Some(variation.clone());
            proposals.push(Proposal {
                example_index: i,
                variation,
                input: d.input.clone(),
                before: d.before.clone(),
                after: d.after.clone(),
                question: "Which result should this input produce?",
                approval_required: true,
                absent_before: d
                    .after
                    .keys()
                    .filter(|k| !d.before.contains_key(*k))
                    .cloned()
                    .collect(),
                absent_after: d
                    .before
                    .keys()
                    .filter(|k| !d.after.contains_key(*k))
                    .cloned()
                    .collect(),
            });
        }
        Self {
            comparison,
            proposals,
            limit_reached,
        }
    }

    /// The caller supplies an empty, single-use destination. Only send
    /// observations. The reviewer reconstructs the candidate questions.
    pub(crate) fn attach(&self, mut file: std::fs::File) -> Result<()> {
        use std::io::Write;
        let mut data = serde_json::to_value(&self.comparison).expect("serializable comparison");
        data.as_object_mut().unwrap().remove("groups");
        data["limit_reached"] = json!(self.limit_reached);
        let bytes = serde_json::to_vec(&data).expect("serializable comparison");
        if bytes.len() as u64 > MAX_OUTPUT {
            return Err(invalid("review exceeds 64 KiB. Use a smaller example"));
        }
        if !file.metadata().is_ok_and(|m| m.is_file() && m.len() == 0) {
            return Err(invalid("the review destination has changed"));
        }
        file.write_all(&bytes)
            .map_err(|_| invalid("cannot write the review"))
    }

    pub(crate) fn complete(&self) -> bool {
        self.comparison.complete()
    }
    pub(crate) fn text(&self) -> String {
        use std::fmt::Write;
        let c = &self.comparison;
        let mut out = format!(
            "{} changed   {} unchanged   {} unresolved\n",
            c.changed,
            c.unchanged,
            c.unresolved.len()
        );
        if self.limit_reached {
            out.push_str("Input limit reached. Some variations were not tested.\n");
        }
        for p in self.proposals.iter().take(3) {
            let _ = writeln!(
                out,
                "\nInput    {}\nBefore   {}\nAfter    {}\n{}",
                p.variation,
                preview(&p.before),
                preview(&p.after),
                p.question
            );
        }
        for u in c.unresolved.iter().take(3) {
            let _ = writeln!(out, "Unresolved  {}", preview(&u.input));
        }
        if self.proposals.len() > 3 || c.unresolved.len() > 3 {
            out.push_str("Use --json for the full list.\n");
        }
        if !self.proposals.is_empty() {
            out.push_str("Review the differences before you change the contract.\n");
        }
        out
    }
}

// Open the runner's empty file before starting either executable. Keep the
// descriptor so a replacement at the same path never receives the report.
pub(crate) fn destination() -> Result<std::fs::File> {
    let path = std::env::var_os("VERDICT_REVIEW_OUTPUT")
        .ok_or_else(|| invalid("no review destination. Run without --attach"))?;
    let meta = std::fs::symlink_metadata(&path)
        .map_err(|_| invalid("cannot inspect the review destination"))?;
    if !meta.is_file() || meta.len() != 0 {
        return Err(invalid(
            "the review destination must be an empty regular file",
        ));
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .map_err(|_| invalid("cannot open the review destination"))?;
    Ok(file)
}

pub(crate) async fn run(
    programs: [&Path; 2],
    seed: Option<&Path>,
    args: &[OsString],
    capture_exit: bool,
    revisions: Vec<String>,
) -> Result<Report> {
    let subjects = match revisions.as_slice() {
        [] => programs.map(|p| p.display().to_string()),
        [a, b]
            if !a.eq_ignore_ascii_case(b)
                && a.len() == b.len()
                && matches!(a.len(), 40 | 64)
                && [a, b]
                    .iter()
                    .all(|s| s.bytes().all(|c| c.is_ascii_hexdigit())) =>
        {
            [a.clone(), b.clone()]
        }
        _ => return Err(invalid("use two different full commit IDs")),
    };
    let seed = seed
        .map(|path| {
            let mut data = Vec::new();
            std::fs::File::open(path)
                .and_then(|f| f.take(MAX_SEED + 1).read_to_end(&mut data))
                .map_err(|e| invalid(format!("cannot read the example. {e}")))?;
            if data.len() as u64 > MAX_SEED {
                return Err(invalid("the example exceeds 16 KiB"));
            }
            decode(&data)
        })
        .transpose()?;
    let inputs = Inputs::generate(seed.as_ref())?;
    let resolved = programs.map(|p| {
        p.canonicalize()
            .map_err(|e| invalid(format!("cannot open {}. {e}", p.display())))
    });
    let [a, b] = resolved;
    let paths = [a?, b?];
    let mut sides = [inputs.cases.clone(), inputs.cases];
    tokio::time::timeout(Duration::from_secs(90), async {
        for _ in 0..2 {
            for (side, program) in sides.iter_mut().zip(&paths) {
                for item in side.values_mut() {
                    let mut data = serde_json::to_vec(&item.input).expect("JSON input");
                    data.push(b'\n');
                    item.observations
                        .push(observe(program, args, &data, capture_exit).await?);
                }
            }
        }
        Ok::<_, Error>(())
    })
    .await
    .map_err(|_| invalid("discovery did not finish within 90 seconds"))??;
    Ok(Report::new(
        diff(&sides[0], &sides[1], subjects)?,
        inputs.limited,
        seed.as_ref(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_nested_fields_before_more_variations_of_early_keys() {
        let seed = json!({"header": (0..28).collect::<Vec<_>>(), "obligations":[{"id":"accept", "mandatory":true}]});
        let generated = Inputs::generate(Some(&seed)).unwrap();
        assert!(generated.limited);
        assert_eq!(generated.cases.len(), MAX_CASES);
        for (key, replacement) in [("id", json!("")), ("mandatory", json!(false))] {
            let mut expected = seed.clone();
            expected["obligations"][0][key] = replacement;
            assert!(generated.cases.values().any(|c| c.input == expected));
        }
    }

    #[test]
    fn escaped_paths_and_numeric_boundaries_stay_replayable() {
        let seed = json!({"~a/b": [9_007_199_254_740_991_i64, -9_007_199_254_740_991_i64]});
        let generated = Inputs::generate(Some(&seed)).unwrap();
        assert!(!generated.limited);
        assert!(generated
            .cases
            .values()
            .all(|c| super::super::validate(&c.input)));
        assert!(generated
            .cases
            .values()
            .any(|c| edit(&seed, &c.input, "") == r#"Set "/~0a~1b/0" to 0"#));
        assert!(generated
            .cases
            .values()
            .any(|c| c.input["~a/b"][0] == seed["~a/b"][1]));
    }

    #[test]
    fn different_causes_with_equal_results_get_separate_questions() {
        let cases = Inputs::generate(Some(&json!({"ok":true}))).unwrap().cases;
        let side = |output: Value| {
            let mut side = cases.clone();
            for c in side.values_mut() {
                c.observations = vec![serde_json::from_value(output.clone()).unwrap(); 2];
            }
            side
        };
        let report = Report::new(
            diff(
                &side(json!({"keep":1,"removed":null})),
                &side(json!({"keep":1,"added":null})),
                ["old".into(), "new".into()],
            )
            .unwrap(),
            false,
            None,
        );
        assert!(cases.len() > 1);
        assert_eq!(report.proposals.len(), cases.len());
        for (i, p) in report.proposals.iter().enumerate() {
            assert_eq!(p.input, report.comparison.differences[i].input);
            assert_eq!(p.absent_before, ["added"]);
            assert_eq!(p.absent_after, ["removed"]);
            assert!(p.before["removed"].is_null());
            assert!(p.approval_required);
        }
    }
}
