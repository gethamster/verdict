//! Whether a new version of a contract extends an old one: it keeps
//! everything the old one demands, and only adds to it or tightens it.
//!
//! [`compare`] reads two parsed contract files and nothing else: no store,
//! no project folder, and no check is run. What it holds a new version to
//! follows from what each field does:
//!
//! - **An obligation** keeps its `id` and what it demands: `claim`,
//!   `falsifier`, `acceptance_rule`, `applicability`, `scope` and
//!   `required_coverage` are the words a pass is taken to prove, `kind` says
//!   what the obligation is about, and `check` names the evidence. `mandatory`
//!   may go from false to true, never back: only mandatory obligations block
//!   a verdict. `origin`, `limitations` and `decision_ref` describe the
//!   obligation and decide nothing, so they may change.
//! - **A check** keeps its `id`, its `run` command and its `expect` text,
//!   which decide a pass; an `expect` may be added where there was none,
//!   since a pass must then also print it. Each file in `files` stays listed,
//!   since a listed file is frozen and a run refuses when it changed.
//!   `inputs` decide when a recorded pass is reused instead of running the
//!   check, so they may only cover more, or go away; a check without them
//!   runs every time. `timeout_secs` may change: a check that times out
//!   could not run, which stops the run and is never a pass or a fail.
//! - **At the top**, `project` and `thread` name the line of versions and
//!   must be the same, and `version` must be higher. `author` and
//!   `decision_refs` are labels, and `parallel` says how the checks are run,
//!   not what passes.
//!
//! By default files are compared by path. With explicit project roots,
//! use the same containment and file digest rules as a freeze.

use crate::contract::{Check, ContractFile, ObligationSpec};
use serde::Serialize;
use std::fmt;

/// One thing a new version changed, on an obligation, a check or the
/// contract itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reason {
    /// `obligation`, `check` or `contract`.
    pub on: &'static str,
    /// The obligation's or check's id; none for the contract itself.
    pub id: Option<String>,
    pub what: String,
}

impl Reason {
    fn obligation(id: &str, what: impl Into<String>) -> Self {
        Self {
            on: "obligation",
            id: Some(id.to_owned()),
            what: what.into(),
        }
    }

    fn check(id: &str, what: impl Into<String>) -> Self {
        Self {
            on: "check",
            id: Some(id.to_owned()),
            what: what.into(),
        }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.id {
            Some(id) => write!(f, "{} `{id}`: {}", self.on, self.what),
            None => f.write_str(&self.what),
        }
    }
}

/// What [`compare`] found. Serialized as `extends --format json` prints it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Comparison {
    /// The new contract extends the old one: `reasons` is empty.
    pub extends: bool,
    /// The two are one contract: the same version, and every field equal.
    pub same: bool,
    pub project: String,
    pub thread: String,
    pub old_version: u32,
    pub new_version: u32,
    /// The ids of the obligations only the new contract has, in its order.
    pub added_obligations: Vec<String>,
    /// The ids of the checks only the new contract has, in its order.
    pub added_checks: Vec<String>,
    /// What the new contract demands more of than the old one did.
    pub tightened: Vec<Reason>,
    /// Why the new contract does not extend the old one; empty when it does.
    pub reasons: Vec<Reason>,
}

/// Compare two versions of a contract. An error says why the two cannot be
/// compared: they are not for the same project and thread.
pub fn compare(old: &ContractFile, new: &ContractFile) -> Result<Comparison, String> {
    for (what, was, is) in [
        ("project", &old.project, &new.project),
        ("thread", &old.thread, &new.thread),
    ] {
        if was != is {
            return Err(format!(
                "the contracts are not versions of one contract: `{what}` is `{was}` in the old \
                 one and `{is}` in the new one"
            ));
        }
    }
    let same = old == new;
    let mut reasons = Vec::new();
    let mut tightened = Vec::new();
    if new.version <= old.version && !same {
        reasons.push(Reason {
            on: "contract",
            id: None,
            what: format!(
                "`version` {} is not higher than {}, and the contract changed",
                new.version, old.version
            ),
        });
    }
    for was in &old.obligations {
        match new.obligations.iter().find(|o| o.id == was.id) {
            Some(is) => obligation(was, is, &mut reasons, &mut tightened),
            None => reasons.push(Reason::obligation(&was.id, "is missing")),
        }
    }
    for was in &old.checks {
        match new.checks.iter().find(|c| c.id == was.id) {
            Some(is) => check(was, is, &mut reasons, &mut tightened),
            None => reasons.push(Reason::check(&was.id, "is missing")),
        }
    }
    Ok(Comparison {
        extends: reasons.is_empty(),
        same,
        project: new.project.clone(),
        thread: new.thread.clone(),
        old_version: old.version,
        new_version: new.version,
        added_obligations: new
            .obligations
            .iter()
            .filter(|o| old.obligations.iter().all(|was| was.id != o.id))
            .map(|o| o.id.clone())
            .collect(),
        added_checks: new
            .checks
            .iter()
            .filter(|c| old.checks.iter().all(|was| was.id != c.id))
            .map(|c| c.id.clone())
            .collect(),
        tightened,
        reasons,
    })
}

/// Review the definitions in two project snapshots. Read every listed file,
/// including additions. A changed definition needs human review even if the
/// contract text is identical. This operation does not execute checks.
pub(crate) fn compare_roots(
    old: &ContractFile,
    new: &ContractFile,
    previous: &std::path::Path,
    current: &std::path::Path,
) -> Result<Comparison, String> {
    fn files(
        contract: &ContractFile,
        root: &std::path::Path,
    ) -> Result<std::collections::BTreeMap<String, String>, String> {
        if !root.is_dir() {
            return Err(format!("{} is not a project directory", root.display()));
        }
        let mut files = std::collections::BTreeMap::new();
        for check in &contract.checks {
            for file in &check.files {
                if !files.contains_key(file) {
                    let digest = crate::contract::hash_listed(root, file).map_err(|why| {
                        format!(
                            "{}: check '{}' lists '{}', which {why}",
                            root.display(),
                            check.id,
                            file
                        )
                    })?;
                    files.insert(file.clone(), digest);
                }
            }
        }
        Ok(files)
    }
    let mut report = compare(old, new)?;
    let before = files(old, previous)?;
    let after = files(new, current)?;
    for check in &old.checks {
        let Some(candidate) = new.checks.iter().find(|c| c.id == check.id) else {
            continue;
        };
        for file in &check.files {
            if candidate.files.contains(file) && before[file] != after[file] {
                report.reasons.push(Reason::check(
                    &check.id,
                    format!("the contents of '{file}' changed. Review the check."),
                ));
            }
        }
    }
    for obligation in &old.obligations {
        if new
            .obligations
            .iter()
            .any(|n| n.id == obligation.id && n.limitations != obligation.limitations)
        {
            report.reasons.push(Reason::obligation(
                &obligation.id,
                "the stated limits changed. Review the coverage.",
            ));
        }
    }
    report.extends = report.reasons.is_empty();
    report.same &= report.extends;
    Ok(report)
}

/// One obligation both contracts have.
fn obligation(
    was: &ObligationSpec,
    is: &ObligationSpec,
    reasons: &mut Vec<Reason>,
    tightened: &mut Vec<Reason>,
) {
    // Named here field by field, so a field added to an obligation later
    // does not compile until it is given a side.
    let ObligationSpec {
        id,
        claim,
        check,
        falsifier,
        kind,
        mandatory,
        acceptance_rule,
        applicability,
        scope,
        limitations: _,
        origin: _,
        required_coverage,
        decision_ref: _,
    } = was;
    for (field, changed) in [
        ("claim", *claim != is.claim),
        ("falsifier", *falsifier != is.falsifier),
        ("check", *check != is.check),
        ("kind", *kind != is.kind),
        ("acceptance_rule", *acceptance_rule != is.acceptance_rule),
        ("applicability", *applicability != is.applicability),
        ("scope", *scope != is.scope),
        (
            "required_coverage",
            *required_coverage != is.required_coverage,
        ),
    ] {
        if changed {
            reasons.push(Reason::obligation(id, format!("`{field}` changed")));
        }
    }
    match (*mandatory, is.mandatory) {
        (true, false) => reasons.push(Reason::obligation(id, "is no longer mandatory")),
        (false, true) => tightened.push(Reason::obligation(id, "is now mandatory")),
        _ => {}
    }
}

/// One check both contracts have.
fn check(was: &Check, is: &Check, reasons: &mut Vec<Reason>, tightened: &mut Vec<Reason>) {
    let Check {
        id,
        run,
        expect,
        unavailable_exit,
        measurement,
        timeout_secs: _,
        files,
        inputs,
    } = was;
    if *measurement != is.measurement {
        reasons.push(Reason::check(id, "`measurement` changed"));
    }
    if *unavailable_exit != is.unavailable_exit {
        reasons.push(Reason::check(id, "`unavailable_exit` changed"));
    }
    if *run != is.run {
        reasons.push(Reason::check(id, "`run` changed"));
    }
    match (expect, &is.expect) {
        (Some(_), None) => reasons.push(Reason::check(id, "`expect` was removed")),
        (Some(was), Some(is)) if was != is => reasons.push(Reason::check(id, "`expect` changed")),
        (None, Some(_)) => tightened.push(Reason::check(id, "now has an `expect`")),
        _ => {}
    }
    for file in files.iter().filter(|f| !is.files.contains(f)) {
        reasons.push(Reason::check(
            id,
            format!("no longer lists the file `{file}`"),
        ));
    }
    for file in is.files.iter().filter(|f| !files.contains(f)) {
        tightened.push(Reason::check(id, format!("now lists the file `{file}`")));
    }
    match (inputs.is_empty(), is.inputs.is_empty()) {
        (true, true) => {}
        (true, false) => reasons.push(Reason::check(
            id,
            "now declares `inputs`, so its pass may be reused; it ran every time",
        )),
        (false, true) => tightened.push(Reason::check(
            id,
            "no longer declares `inputs`, so it runs every time",
        )),
        (false, false) => {
            for input in inputs.iter().filter(|i| !covered(i, &is.inputs)) {
                reasons.push(Reason::check(
                    id,
                    format!("its `inputs` no longer cover `{input}`"),
                ));
            }
            for input in is.inputs.iter().filter(|i| !covered(i, inputs)) {
                tightened.push(Reason::check(
                    id,
                    format!("its `inputs` now cover `{input}`"),
                ));
            }
        }
    }
}

/// Whether `inputs` cover the input `path`: one of them is `path`, or a
/// folder above it. An input stands for a file or for everything under a
/// folder, which may end in one `/`.
fn covered(path: &str, inputs: &[String]) -> bool {
    let bare = |p: &str| p.strip_suffix('/').unwrap_or(p).to_owned();
    let path = bare(path);
    inputs.iter().any(|input| {
        let input = bare(input);
        path == input
            || path
                .strip_prefix(&input)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

impl Comparison {
    /// What `extends` prints: one line when the new contract extends the old
    /// one, saying what it adds, else one line per reason.
    pub fn text(&self) -> String {
        let name = format!("{}/{}", self.project, self.thread);
        if !self.extends {
            let lines: Vec<String> = self.reasons.iter().map(Reason::to_string).collect();
            return lines.join("\n") + "\n";
        }
        if self.same {
            return format!("{name} v{}: the same contract\n", self.new_version);
        }
        let mut line = format!(
            "{name} v{} extends v{}: adds {} and {}",
            self.new_version,
            self.old_version,
            counted("obligation", &self.added_obligations),
            counted("check", &self.added_checks),
        );
        if !self.tightened.is_empty() {
            let all: Vec<String> = self.tightened.iter().map(Reason::to_string).collect();
            line.push_str(&format!("; tightened: {}", all.join(", ")));
        }
        line.push('\n');
        line
    }
}

/// `no check`, `1 check (a)` or `2 checks (a, b)`.
fn counted(what: &str, ids: &[String]) -> String {
    match ids.len() {
        0 => format!("no {what}"),
        1 => format!("1 {what} ({})", ids[0]),
        n => format!("{n} {what}s ({})", ids.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = r#"
project = "p"
thread = "t"
version = 1

[[check]]
id = "tests"
run = "cargo test"
expect = "ok"
files = ["a.sh"]
inputs = ["src/a", "Cargo.lock"]

[[check]]
id = "lint"
run = "cargo clippy"

[[obligation]]
id = "pass"
claim = "The tests pass."
falsifier = "a test fails"
check = "tests"

[[obligation]]
id = "clean"
claim = "No lint."
falsifier = "a lint"
check = "lint"
mandatory = false
"#;

    fn parse(text: &str) -> ContractFile {
        ContractFile::parse(text).unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    /// OLD at version 2, with each `(from, to)` replaced in it once.
    fn changed(edits: &[(&str, &str)]) -> ContractFile {
        let mut text = OLD.replace("version = 1", "version = 2");
        for (from, to) in edits {
            assert!(text.contains(from), "OLD holds no {from:?}");
            text = text.replacen(from, to, 1);
        }
        parse(&text)
    }

    /// The reasons OLD with `edits` does not extend OLD, as printed.
    fn reasons(edits: &[(&str, &str)]) -> Vec<String> {
        let c = compare(&parse(OLD), &changed(edits)).unwrap();
        assert_eq!(c.extends, c.reasons.is_empty());
        c.reasons.iter().map(Reason::to_string).collect()
    }

    /// What OLD with `edits` tightened, as printed; it must extend OLD.
    fn tightened(edits: &[(&str, &str)]) -> Vec<String> {
        let c = compare(&parse(OLD), &changed(edits)).unwrap();
        assert_eq!(c.reasons, [], "{edits:?}");
        c.tightened.iter().map(Reason::to_string).collect()
    }

    #[test]
    fn a_higher_version_that_adds_extends() {
        let new = changed(&[]);
        let c = compare(&parse(OLD), &new).unwrap();
        assert!(c.extends && !c.same);
        assert_eq!(
            c.text(),
            "p/t v2 extends v1: adds no obligation and no check\n"
        );

        let more = format!(
            "{}\n[[check]]\nid = \"new\"\nrun = \"true\"\n\n[[check]]\nid = \"more\"\nrun = \"true\"\n\n\
             [[obligation]]\nid = \"extra\"\nclaim = \"c\"\nfalsifier = \"f\"\ncheck = \"new\"\n",
            OLD.replace("version = 1", "version = 5")
        );
        let c = compare(&parse(OLD), &parse(&more)).unwrap();
        assert!(c.extends);
        assert_eq!(c.added_obligations, ["extra"]);
        assert_eq!(c.added_checks, ["new", "more"]);
        assert_eq!(
            c.text(),
            "p/t v5 extends v1: adds 1 obligation (extra) and 2 checks (new, more)\n"
        );
        // The other way round, the same two are a contract that lost them.
        let back = compare(&parse(&more), &parse(OLD)).unwrap();
        assert!(!back.extends);
        assert_eq!(
            back.text(),
            "`version` 1 is not higher than 5, and the contract changed\n\
             obligation `extra`: is missing\ncheck `new`: is missing\ncheck `more`: is missing\n"
        );
    }

    #[test]
    fn the_version_must_be_higher_unless_nothing_changed() {
        let old = parse(OLD);
        let c = compare(&old, &old).unwrap();
        assert!(c.extends && c.same);
        assert_eq!(c.text(), "p/t v1: the same contract\n");
        // The same contract, written another way: a default spelled out.
        let spelled = parse(&OLD.replace(
            "run = \"cargo clippy\"",
            "run = \"cargo clippy\"\ntimeout_secs = 600",
        ));
        assert!(compare(&old, &spelled).unwrap().same);

        // The same version with anything changed, even a descriptive field.
        let relabeled =
            parse(&OLD.replace("check = \"lint\"", "check = \"lint\"\norigin = \"signal\""));
        let c = compare(&old, &relabeled).unwrap();
        assert!(!c.extends && !c.same);
        assert_eq!(
            c.text(),
            "`version` 1 is not higher than 1, and the contract changed\n"
        );
        // A lower version is never the same contract.
        let c = compare(&changed(&[]), &old).unwrap();
        assert!(!c.extends && !c.same);
        assert_eq!(
            c.text(),
            "`version` 1 is not higher than 2, and the contract changed\n"
        );
    }

    #[test]
    fn another_project_or_thread_cannot_be_compared() {
        let old = parse(OLD);
        for (from, to, says) in [
            (
                "project = \"p\"",
                "project = \"q\"",
                "`project` is `p` in the old one and `q`",
            ),
            (
                "thread = \"t\"",
                "thread = \"u\"",
                "`thread` is `t` in the old one and `u`",
            ),
        ] {
            let e = compare(&old, &changed(&[(from, to)])).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
    }

    #[test]
    fn an_obligation_keeps_what_it_demands() {
        assert_eq!(
            reasons(&[(
                "claim = \"The tests pass.\"",
                "claim = \"Most tests pass.\""
            )]),
            ["obligation `pass`: `claim` changed"]
        );
        assert_eq!(
            reasons(&[(
                "falsifier = \"a test fails\"",
                "falsifier = \"all tests fail\""
            )]),
            ["obligation `pass`: `falsifier` changed"]
        );
        assert_eq!(
            reasons(&[("check = \"tests\"", "check = \"lint\"")]),
            ["obligation `pass`: `check` changed"]
        );
        for (field, value) in [
            ("kind", "security"),
            ("acceptance_rule", "mostly"),
            ("applicability", "on Linux"),
            ("scope", "the server"),
            ("required_coverage", "some"),
        ] {
            assert_eq!(
                reasons(&[(
                    "check = \"tests\"",
                    &format!("check = \"tests\"\n{field} = \"{value}\"")
                )]),
                [format!("obligation `pass`: `{field}` changed")]
            );
        }
        // Removed, or renamed: the old id is gone.
        assert_eq!(
            reasons(&[("id = \"clean\"", "id = \"tidy\"")]),
            ["obligation `clean`: is missing"]
        );
    }

    #[test]
    fn an_obligation_may_become_mandatory_and_never_optional() {
        assert_eq!(
            tightened(&[("mandatory = false", "mandatory = true")]),
            ["obligation `clean`: is now mandatory"]
        );
        assert_eq!(
            reasons(&[
                ("mandatory = false\n", ""),
                ("check = \"tests\"", "check = \"tests\"\nmandatory = false"),
            ]),
            ["obligation `pass`: is no longer mandatory"]
        );
    }

    #[test]
    fn what_describes_an_obligation_may_change() {
        assert_eq!(
            tightened(&[(
                "check = \"tests\"",
                "check = \"tests\"\norigin = \"signal\"\nlimitations = \"unit tests only\"\ndecision_ref = \"adr/1\""
            )]),
            [] as [&str; 0]
        );
    }

    #[test]
    fn a_changed_limit_needs_review_even_with_identical_check_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.sh"), "true").unwrap();
        let old = parse(OLD);
        let mut new = changed(&[]);
        new.obligations[0].limitations = "Only the first eight outcomes.".into();
        assert!(compare(&old, &new).unwrap().extends);
        let report = compare_roots(&old, &new, root.path(), root.path()).unwrap();
        assert!(!report.extends);
        assert_eq!(report.reasons[0].id.as_deref(), Some("pass"));
    }

    #[cfg(unix)]
    #[test]
    fn comparing_files_uses_the_same_project_boundary_as_freezing() {
        let outside = tempfile::NamedTempFile::new().unwrap();
        let tree = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), tree.path().join("a.sh")).unwrap();
        let old = parse(OLD);
        assert!(compare_roots(&old, &old, tree.path(), tree.path())
            .unwrap_err()
            .contains("leaves the project folder"));
    }

    #[test]
    fn a_check_keeps_what_runs_and_what_passes() {
        assert_eq!(
            reasons(&[("run = \"cargo test\"", "run = \"true\"")]),
            ["check `tests`: `run` changed"]
        );
        assert_eq!(
            reasons(&[("expect = \"ok\"", "expect = \"o\"")]),
            ["check `tests`: `expect` changed"]
        );
        assert_eq!(
            reasons(&[("expect = \"ok\"\n", "")]),
            ["check `tests`: `expect` was removed"]
        );
        assert_eq!(
            tightened(&[(
                "run = \"cargo clippy\"",
                "run = \"cargo clippy\"\nexpect = \"0 warnings\""
            )]),
            ["check `lint`: now has an `expect`"]
        );
        // Removed, or renamed: the old id is gone, and its obligation names
        // another check.
        assert_eq!(
            reasons(&[
                ("id = \"lint\"", "id = \"clippy\""),
                ("check = \"lint\"", "check = \"clippy\"")
            ]),
            [
                "obligation `clean`: `check` changed",
                "check `lint`: is missing"
            ]
        );
        // How long it may take, and how the checks are run, decide no pass.
        assert_eq!(
            tightened(&[
                ("expect = \"ok\"", "expect = \"ok\"\ntimeout_secs = 5"),
                (
                    "version = 2",
                    "version = 2\nparallel = true\nauthor = \"a\"\ndecision_refs = [\"d\"]"
                ),
            ]),
            [] as [&str; 0]
        );
    }

    #[test]
    fn a_listed_file_stays_listed() {
        assert_eq!(
            reasons(&[("files = [\"a.sh\"]", "files = [\"b.sh\"]")]),
            ["check `tests`: no longer lists the file `a.sh`"]
        );
        assert_eq!(
            reasons(&[("files = [\"a.sh\"]\n", "")]),
            ["check `tests`: no longer lists the file `a.sh`"]
        );
        assert_eq!(
            tightened(&[("files = [\"a.sh\"]", "files = [\"b.sh\", \"a.sh\"]")]),
            ["check `tests`: now lists the file `b.sh`"]
        );
    }

    #[test]
    fn inputs_may_cover_more_and_never_less() {
        let inputs = "inputs = [\"src/a\", \"Cargo.lock\"]";
        assert_eq!(
            reasons(&[(inputs, "inputs = [\"src/a\"]")]),
            ["check `tests`: its `inputs` no longer cover `Cargo.lock`"]
        );
        // `src/ab` is not under `src/a`, and a file under it is less than it.
        assert_eq!(
            reasons(&[(inputs, "inputs = [\"src/ab\", \"src/a/x\", \"Cargo.lock\"]")]),
            ["check `tests`: its `inputs` no longer cover `src/a`"]
        );
        // A folder above covers it, with or without its `/`.
        assert_eq!(
            tightened(&[(inputs, "inputs = [\"src/\", \"Cargo.lock\", \"build.rs\"]")]),
            [
                "check `tests`: its `inputs` now cover `src/`",
                "check `tests`: its `inputs` now cover `build.rs`"
            ]
        );
        assert_eq!(
            tightened(&[(inputs, "inputs = [\"Cargo.lock\", \"src/a/\"]")]),
            [] as [&str; 0]
        );
        // Without inputs a check runs every time.
        assert_eq!(
            tightened(&[(&format!("{inputs}\n"), "")]),
            ["check `tests`: no longer declares `inputs`, so it runs every time"]
        );
        assert_eq!(
            reasons(&[(
                "run = \"cargo clippy\"",
                "run = \"cargo clippy\"\ninputs = [\"src\"]"
            )]),
            ["check `lint`: now declares `inputs`, so its pass may be reused; it ran every time"]
        );
    }

    #[test]
    fn the_json_names_every_fact() {
        let c = compare(
            &parse(OLD),
            &changed(&[
                ("mandatory = false", "mandatory = true"),
                ("expect = \"ok\"\n", ""),
            ]),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            serde_json::json!({
                "extends": false,
                "same": false,
                "project": "p",
                "thread": "t",
                "old_version": 1,
                "new_version": 2,
                "added_obligations": [],
                "added_checks": [],
                "tightened": [{"on": "obligation", "id": "clean", "what": "is now mandatory"}],
                "reasons": [{"on": "check", "id": "tests", "what": "`expect` was removed"}],
            })
        );
        assert_eq!(
            tightened(&[("mandatory = false", "mandatory = true")]),
            ["obligation `clean`: is now mandatory"]
        );
        let c = compare(
            &parse(OLD),
            &changed(&[("mandatory = false", "mandatory = true")]),
        )
        .unwrap();
        assert_eq!(
            c.text(),
            "p/t v2 extends v1: adds no obligation and no check; tightened: obligation `clean`: is now mandatory\n"
        );
    }
}
