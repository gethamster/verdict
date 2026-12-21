//! The contract file, `.verdict/contract.toml`: checks (commands that
//! produce evidence) and the obligations they prove.
//!
//! A project has one standing contract, and may hold a contract for each
//! change beside it, at `.verdict/changes/<name>/contract.toml`
//! ([`Project::load_all`]).
//!
//! The file names a contract by project, thread and version; the tenant comes
//! from the connection (`--tenant`). Defaults are part of the file format and
//! never change, so the same file always freezes to the same contract.

use crate::{Error, Result};
use oss_verdict_schema::digest::{contract_digest, ContractInput};
use oss_verdict_schema::obligation::{
    EvidenceRequirement, Obligation, ObligationKind, ObligationOrigin,
};
use oss_verdict_server::contracts::FreezeRequest;
use oss_verdict_store::StoredContract;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

/// The standing contract, from the project folder.
pub const FILE: &str = ".verdict/contract.toml";
/// The folder of change contracts, from the project folder: one folder per
/// change, each holding a [`CHANGE_FILE`].
pub const CHANGES: &str = ".verdict/changes";
/// A change contract's file name in its folder.
pub const CHANGE_FILE: &str = "contract.toml";
pub const ROOT: &str = ".verdict";
pub const OLD_ROOT: &str = ".oss-verdict";
const OLD_FILE: &str = ".oss-verdict/contract.toml";
const OLD_CHANGES: &str = ".oss-verdict/changes";

fn select(current: bool, old: bool) -> Result<&'static str> {
    match (current,old) {
        (true,true) => Err(Error::Usage("Two contract folders contain project files. Keep one contract folder or specify --contract FILE.".into())),
        (false,true) => Ok(OLD_FILE),
        _ => Ok(FILE),
    }
}

pub fn standing(dir: &Path) -> Result<&'static str> {
    let exists = |path: &str| -> Result<bool> {
        match std::fs::symlink_metadata(dir.join(path)) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(Error::Usage(format!("Cannot inspect {path}. {e}"))),
        }
    };
    select(
        exists(FILE)? || exists(CHANGES)?,
        exists(OLD_FILE)? || exists(OLD_CHANGES)?,
    )
}

pub fn standing_in<'a>(paths: impl Iterator<Item = &'a str>) -> Result<&'static str> {
    let (mut current, mut old) = (false, false);
    for path in paths {
        current |= path.starts_with(".verdict/");
        old |= path.starts_with(".oss-verdict/");
    }
    select(current, old)
}

/// The line that opens the block holding the contract in a Markdown
/// document. A line of three backticks closes it.
pub const DOCUMENT_BLOCK: &str = "```toml verdict-contract";

/// A parsed and validated contract file. [`ContractFile::parse`] is the only
/// way to make one.
#[derive(Debug, Clone, PartialEq)]
pub struct ContractFile {
    pub project: String,
    pub thread: String,
    /// Bump this to freeze any change to the checks, obligations or
    /// decision_refs.
    pub version: u32,
    /// Who wrote the obligations: a person or a model id.
    pub author: String,
    pub decision_refs: Vec<String>,
    /// The author's promise that the checks share no files, ports or other
    /// state, so `run` may run them at once. Without it they run one at a
    /// time on every machine.
    pub parallel: bool,
    pub checks: Vec<Check>,
    pub obligations: Vec<ObligationSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    project: String,
    thread: String,
    version: u32,
    #[serde(default = "default_author")]
    author: String,
    #[serde(default)]
    decision_refs: Vec<String>,
    #[serde(default)]
    parallel: bool,
    #[serde(rename = "check", default)]
    checks: Vec<Check>,
    #[serde(rename = "obligation", default)]
    obligations: Vec<ObligationSpec>,
}

/// A command whose result is evidence. It runs with `sh -c` in the project
/// directory. Serialized as it is frozen with the contract (see
/// [`Project::input`] for what `parallel = true` and `files` add).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub run: String,
    /// Text that must appear in the output for a pass, so a command that
    /// exits 0 without doing its work fails. It is matched as plain text; to
    /// fail a run that tested nothing, choose text such a run would not print.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<String>,
    /// Exit status meaning this check could not obtain its evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_exit: Option<u8>,
    /// Require a structured measurement from this check.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub measurement: bool,
    /// Always frozen explicitly, so the default can never change a frozen
    /// contract.
    #[serde(default = "default_timeout")]
    pub timeout_secs: NonZeroU64,
    /// Files the check depends on, such as a script it runs: paths from the
    /// project folder, with `/`. `freeze` stores each one's SHA-256 with the
    /// contract, and `run` refuses when one no longer has it. Left out when
    /// empty, so a contract without any freezes as it did before `files`
    /// existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// What the check's result depends on, by the author's word: files, or
    /// folders with everything under them, as paths from the project folder,
    /// with `/`. While the files they name are the same, `run` reuses the
    /// check's recorded pass instead of running it. Nothing has to exist
    /// under an input yet. Frozen as listed, and left out when empty, so a
    /// contract without any freezes as it did before `inputs` existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
}

/// A file a check lists, as it is frozen with the contract.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FrozenFile {
    /// As the check lists it.
    pub path: String,
    /// Of the file's bytes, in hex.
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ObligationSpec {
    pub id: String,
    pub claim: String,
    /// The check whose result is this obligation's evidence.
    pub check: String,
    pub falsifier: String,
    #[serde(default = "default_kind")]
    pub kind: ObligationKind,
    #[serde(default = "yes")]
    pub mandatory: bool,
    #[serde(default = "default_acceptance")]
    pub acceptance_rule: String,
    #[serde(default = "default_applicability")]
    pub applicability: String,
    #[serde(default)]
    pub scope: String,
    /// What the obligation's evidence does not show. The file gives one
    /// string, or a list of non-empty strings, which is frozen as those
    /// strings joined with "; ": the same contract as that one string.
    #[serde(default, deserialize_with = "limitations")]
    pub limitations: String,
    #[serde(default = "default_origin")]
    pub origin: ObligationOrigin,
    /// How much evidence counts as enough, in words.
    #[serde(default = "default_coverage")]
    pub required_coverage: String,
    /// The decision this obligation enforces (a decision-log id, an ADR path,
    /// an issue URL). The service can list the verdicts that weighed it
    /// (`GET /v1/verdicts?decision_ref=`).
    pub decision_ref: Option<String>,
}

/// An obligation's `limitations`: a string as it is, or a list of non-empty
/// strings joined with "; ".
fn limitations<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    const WHAT: &str = "`limitations` is a string or a list of non-empty strings";
    struct Limitations;
    impl<'de> serde::de::Visitor<'de> for Limitations {
        type Value = String;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a string or a list of non-empty strings for `limitations`")
        }

        fn visit_str<E: serde::de::Error>(self, text: &str) -> std::result::Result<String, E> {
            Ok(text.to_owned())
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut list: A,
        ) -> std::result::Result<String, A::Error> {
            use serde::de::Error;
            let mut all = Vec::new();
            while let Some(item) = list.next_element::<toml::Value>()? {
                match item {
                    toml::Value::String(text) if !text.is_empty() => all.push(text),
                    toml::Value::String(_) => {
                        return Err(A::Error::custom(format!(
                            "{WHAT}, and one in the list is empty"
                        )))
                    }
                    other => {
                        return Err(A::Error::custom(format!(
                            "{WHAT}, and the list holds a value that is not a string ({})",
                            other.type_str()
                        )))
                    }
                }
            }
            if all.is_empty() {
                return Err(A::Error::custom(format!("{WHAT}, and the list is empty")));
            }
            Ok(all.join("; "))
        }
    }
    d.deserialize_any(Limitations)
}

fn default_author() -> String {
    "unspecified".into()
}
fn default_timeout() -> NonZeroU64 {
    NonZeroU64::new(600).expect("600 is not zero")
}
fn default_kind() -> ObligationKind {
    ObligationKind::Outcome
}
fn yes() -> bool {
    true
}
fn default_acceptance() -> String {
    "the check passes".into()
}
fn default_coverage() -> String {
    "the check passes".into()
}
fn default_applicability() -> String {
    "always".into()
}
fn default_origin() -> ObligationOrigin {
    ObligationOrigin::ExplicitUserRequirement
}

/// A key segment must survive a URL path unchanged.
fn segment_ok(what: &str, v: &str) -> std::result::Result<(), String> {
    if v.is_empty() || v == "." || v == ".." || v.contains('/') || v.chars().any(char::is_control) {
        return Err(format!(
            "`{what}` must be non-empty, not `.` or `..`, and contain no `/` or control characters"
        ));
    }
    Ok(())
}

/// Why a check may not list `path` in `files` or `inputs`, if it may not:
/// only a path that stays in the project folder, whatever is on disk.
pub(crate) fn listed_path_problem(path: &str) -> Option<&'static str> {
    use std::path::Component;
    let p = Path::new(path);
    if path.is_empty() {
        Some("is empty")
    } else if path.contains('\\') || path.chars().any(char::is_control) {
        Some("holds a `\\` or a control character; write it with `/`")
    } else if p.is_absolute() || path.starts_with('/') {
        Some("is absolute; give its path from the project folder")
    } else if !p.components().all(|c| matches!(c, Component::Normal(_))) {
        Some("holds `.`, `..` or a drive; give its path from the project folder")
    } else {
        None
    }
}

/// Why a check may not declare `path` in `inputs`, if it may not: a file or
/// folder in the project folder, each name on the way spelled out. A folder
/// may end in one `/`.
fn input_problem(path: &str) -> Option<&'static str> {
    if let Some(problem) = listed_path_problem(path) {
        return Some(problem);
    }
    let names = path.strip_suffix('/').unwrap_or(path);
    names
        .split('/')
        .any(str::is_empty)
        .then_some("holds an empty name between or after its `/`")
}

impl ContractFile {
    /// Parse and validate.
    pub fn parse(text: &str) -> std::result::Result<Self, String> {
        let r: Raw = toml::from_str(text).map_err(|e: toml::de::Error| {
            let message = e.to_string();
            if message.contains("unknown field `obligation`") {
                format!(
                    "{message}\nIn an [[obligation]], write `falsifier` instead of `obligation`."
                )
            } else {
                message
            }
        })?;
        let c = Self {
            project: r.project,
            thread: r.thread,
            version: r.version,
            author: r.author,
            decision_refs: r.decision_refs,
            parallel: r.parallel,
            checks: r.checks,
            obligations: r.obligations,
        };
        c.validate()?;
        Ok(c)
    }

    /// The contract the file at `path` holds, with no project around it: a
    /// TOML contract file, or a Markdown document (a name ending in `.md`)
    /// with its one [`DOCUMENT_BLOCK`] block. An error names the file.
    pub fn read(path: &Path) -> Result<Self> {
        let name = path.display().to_string();
        let usage = |e: String| Error::Usage(format!("{name}: {e}"));
        let mut text = std::fs::read_to_string(path)
            .map_err(|e| Error::Usage(format!("cannot read {name}: {e}")))?;
        if is_document(path) {
            text = document_block(&text).map_err(usage)?;
        }
        Self::parse(&text).map_err(usage)
    }

    fn validate(&self) -> std::result::Result<(), String> {
        segment_ok("project", &self.project)?;
        segment_ok("thread", &self.thread)?;
        let mut checks = HashSet::new();
        for c in &self.checks {
            if c.id.trim().is_empty() || c.run.trim().is_empty() {
                return Err("every check needs an `id` and a `run` command".into());
            }
            if !checks.insert(c.id.as_str()) {
                return Err(format!("check `{}` is defined twice", c.id));
            }
            if c.expect.as_deref() == Some("") {
                return Err(format!(
                    "check `{}`: `expect` must not be empty; leave it out instead",
                    c.id
                ));
            }
            if let Some(code) = c.unavailable_exit {
                if code == 0 || code >= 126 {
                    return Err(format!(
                        "check `{}`: unavailable_exit must be between 1 and 125",
                        c.id
                    ));
                }
            }
            let mut files = HashSet::new();
            for f in &c.files {
                if let Some(problem) = listed_path_problem(f) {
                    return Err(format!("check `{}`: the file {f:?} {problem}", c.id));
                }
                if !files.insert(f.as_str()) {
                    return Err(format!("check `{}` lists the file `{f}` twice", c.id));
                }
            }
            for i in &c.inputs {
                if let Some(problem) = input_problem(i) {
                    return Err(format!("check `{}`: the input {i:?} {problem}", c.id));
                }
            }
        }
        let mut obligations = HashSet::new();
        for o in &self.obligations {
            if [&o.id, &o.claim, &o.falsifier]
                .iter()
                .any(|s| s.trim().is_empty())
            {
                return Err("every obligation needs an `id`, a `claim` and a `falsifier`".into());
            }
            if !obligations.insert(o.id.as_str()) {
                return Err(format!("obligation `{}` is defined twice", o.id));
            }
            if !checks.contains(o.check.as_str()) {
                return Err(format!(
                    "obligation `{}` uses check `{}`, which is not defined",
                    o.id, o.check
                ));
            }
        }
        if !self.obligations.iter().any(|o| o.mandatory) {
            return Err("at least one obligation must be mandatory".into());
        }
        // The schema's own rules (decision_ref, names), worded as it words them.
        oss_verdict_schema::obligation::validate_obligations(&self.obligations())
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn obligations(&self) -> Vec<Obligation> {
        self.obligations
            .iter()
            .map(|o| Obligation {
                id: o.id.clone(),
                claim: o.claim.clone(),
                kind: o.kind.clone(),
                mandatory: o.mandatory,
                applicability: o.applicability.clone(),
                scope: o.scope.clone(),
                evidence_requirement: EvidenceRequirement {
                    producer: o.check.clone(),
                    required_coverage: o.required_coverage.clone(),
                    min_confidence: None,
                },
                acceptance_rule: o.acceptance_rule.clone(),
                falsifier: o.falsifier.clone(),
                limitations: o.limitations.clone(),
                origin: o.origin.clone(),
                decision_ref: o.decision_ref.clone(),
            })
            .collect()
    }
}

/// A contract file, the tenant it is frozen under, and the directory whose
/// files are judged.
#[derive(Debug, Clone)]
pub struct Project {
    pub dir: PathBuf,
    pub tenant: String,
    pub contract: ContractFile,
    /// The contract file, as messages name it: from the project folder for
    /// the standing contract and the change contracts.
    pub file: String,
    /// The SHA-256, in hex, of the Markdown document the contract was read
    /// from; none for a TOML file.
    pub source: Option<String>,
}

/// A listed file that no longer is the one frozen with its contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unpinned {
    pub check: String,
    pub path: String,
    /// What it is now: `differs from the file frozen with the contract`,
    /// or why it cannot be read.
    pub how: String,
}

impl Project {
    pub fn load(dir: &Path, tenant: &str) -> Result<Self> {
        let file = standing(dir)?;
        let mut p = Self::load_from(dir, &dir.join(file), tenant)?;
        p.file = file.into();
        Ok(p)
    }

    /// A project whose contract file lives elsewhere. A file whose name ends
    /// in `.md` is a Markdown document that holds the contract
    /// ([`Project::from_document`]).
    pub fn load_from(dir: &Path, path: &Path, tenant: &str) -> Result<Self> {
        segment_ok("tenant", tenant).map_err(Error::Usage)?;
        let name = path.display().to_string();
        if is_document(path) {
            let text = std::fs::read_to_string(path)
                .map_err(|e| Error::Usage(format!("cannot read {name}: {e}")))?;
            return Self::from_document(dir, &text, &name, tenant);
        }
        let text = std::fs::read_to_string(path).map_err(|e| {
            Error::Usage(format!(
                "cannot read {name}: {e}. Create one with `verdict init`."
            ))
        })?;
        Self::from_text(dir, &text, &name, tenant)
    }

    /// A project whose contract is the one [`DOCUMENT_BLOCK`] block of the
    /// Markdown document `text`, read as a contract file's text is. `source`
    /// is the SHA-256 of the whole document.
    pub fn from_document(dir: &Path, text: &str, name: &str, tenant: &str) -> Result<Self> {
        let block = document_block(text).map_err(|e| Error::Usage(format!("{name}: {e}")))?;
        let mut p = Self::from_text(dir, &block, name, tenant)?;
        p.source = Some(hex::encode(Sha256::digest(text.as_bytes())));
        Ok(p)
    }

    /// The standing contract, then every change contract in the order of
    /// their folders' names: each `.verdict/changes/<name>/contract.toml`.
    /// A folder there without a contract is refused, so a contract cannot be
    /// set aside by renaming it, as are two contracts for one project and
    /// thread.
    pub fn load_all(dir: &Path, tenant: &str) -> Result<Vec<Self>> {
        let mut all = vec![Self::load(dir, tenant)?];
        for file in change_files(dir)? {
            let mut p = Self::load_from(dir, &dir.join(&file), tenant)?;
            p.file = file;
            all.push(p);
        }
        distinct(&all)?;
        Ok(all)
    }

    /// The contracts of several contract files, each read as
    /// [`Project::load_from`] reads it, in the order given. Every file is
    /// read before any is used, so one that cannot be read or is not a
    /// contract refuses them all. A file named twice is refused, as are two
    /// contracts for one project and thread.
    pub fn load_each(dir: &Path, paths: &[PathBuf], tenant: &str) -> Result<Vec<Self>> {
        named_once(paths, true)?;
        let all = paths
            .iter()
            .map(|path| Self::load_from(dir, path, tenant))
            .collect::<Result<Vec<_>>>()?;
        distinct(&all)?;
        Ok(all)
    }

    /// [`Project::load_all`] from contract files already read, for example
    /// from a commit: `(path from the project folder, text)` each, in any
    /// order. `origin` says where they came from in errors (` in REV`).
    pub fn all_from_texts(
        dir: &Path,
        files: &[(String, String)],
        origin: &str,
        tenant: &str,
    ) -> Result<Vec<Self>> {
        let mut files: Vec<&(String, String)> = files.iter().collect();
        // The standing contract first, then the changes by name.
        let file = standing_in(files.iter().map(|p| p.0.as_str()))?;
        files.sort_by_key(|(path, _)| (path != file, path.clone()));
        if files.first().map(|(path, _)| path.as_str()) != Some(file) {
            return Err(Error::Usage(format!("there is no {file}{origin}")));
        }
        let mut all = Vec::with_capacity(files.len());
        for (path, text) in files {
            let mut p = Self::from_text(dir, text, &format!("{path}{origin}"), tenant)?;
            p.file = path.clone();
            all.push(p);
        }
        distinct(&all)?;
        Ok(all)
    }

    /// A project whose contract file's text is already read, for example from
    /// a commit. `name` says where it came from in errors.
    pub fn from_text(dir: &Path, text: &str, name: &str, tenant: &str) -> Result<Self> {
        segment_ok("tenant", tenant).map_err(Error::Usage)?;
        let contract =
            ContractFile::parse(text).map_err(|e| Error::Usage(format!("{name}: {e}")))?;
        Ok(Self {
            dir: dir.to_owned(),
            tenant: tenant.to_owned(),
            contract,
            file: name.to_owned(),
            source: None,
        })
    }

    /// The contract as the schema digests it, with the files its checks list
    /// read from the project folder now. The service keeps the checks as it
    /// is given them, so two things are frozen there:
    ///
    /// - `parallel = true`, as `"parallel": true` on every check (a contract
    ///   has at least one);
    /// - a check's `files`, as `"files": [{"path", "sha256"}, …]` on that
    ///   check, in the order it lists them.
    ///
    /// A check's `inputs` are frozen as the file lists them, as paths.
    ///
    /// Without either nothing is added, so the contract freezes as it did
    /// before they existed. A listed file that is missing, is not a regular
    /// file or leaves the project folder is refused.
    pub fn input(&self) -> Result<ContractInput> {
        self.input_with(|check, path| {
            hash_listed(&self.dir, path).map_err(|why| {
                Error::Usage(format!(
                    "{}: check `{}` lists the file `{path}`, which {why}. Nothing was frozen.",
                    self.file, check.id
                ))
            })
        })
    }

    /// [`Project::input`], with each listed file's SHA-256 from `sha256`.
    fn input_with(&self, sha256: impl Fn(&Check, &str) -> Result<String>) -> Result<ContractInput> {
        let c = &self.contract;
        let mut checks = serde_json::to_value(&c.checks).expect("checks serialize");
        for (check, frozen) in c
            .checks
            .iter()
            .zip(checks.as_array_mut().into_iter().flatten())
        {
            if c.parallel {
                frozen[PARALLEL] = true.into();
            }
            if !check.files.is_empty() {
                let mut files = Vec::with_capacity(check.files.len());
                for path in &check.files {
                    files.push(FrozenFile {
                        path: path.clone(),
                        sha256: sha256(check, path)?,
                    });
                }
                frozen[FILES] = serde_json::to_value(files).expect("files serialize");
            }
        }
        Ok(ContractInput {
            tenant: self.tenant.clone(),
            project: c.project.clone(),
            thread: c.thread.clone(),
            version: c.version,
            checks,
            obligations: c.obligations(),
            decision_refs: c.decision_refs.clone(),
            content_hashes: BTreeMap::new(),
        })
    }

    /// The body of `POST /v1/contracts`.
    pub fn freeze_request(&self) -> Result<FreezeRequest> {
        Ok(FreezeRequest {
            input: self.input()?,
            author_model: self.contract.author.clone(),
        })
    }

    /// The digest this file freezes to, with the listed files as they are
    /// now.
    pub fn digest(&self) -> Result<String> {
        self.digest_of(&self.input()?)
    }

    /// The digest `input`, made from this file, freezes to.
    pub fn digest_of(&self, input: &ContractInput) -> Result<String> {
        contract_digest(input).map_err(|e| Error::Usage(format!("{}: {e}", self.file)))
    }

    /// Whether `stored` is the contract this file froze to: the same file,
    /// listing the same files. It reads nothing from disk, so it says
    /// nothing about what the listed files hold now; that is
    /// [`Project::unpinned`].
    pub fn matches(&self, stored: &StoredContract) -> Result<bool> {
        let frozen = frozen_files(stored)?;
        let input = self.input_with(|check, path| {
            // A file the frozen check does not list has no hash to take, so
            // the digests differ.
            Ok(frozen
                .iter()
                .find(|(id, f)| *id == check.id && f.path == path)
                .map(|(_, f)| f.sha256.clone())
                .unwrap_or_default())
        })?;
        if stored.contract.digest != self.digest_of(&input)? {
            return Ok(false);
        }
        // The digest labels the expected contract. Compare the actual stored
        // definition too, before a run can use its checks or reuse a decision.
        let key = &stored.contract.key;
        if key.tenant != input.tenant
            || key.project != input.project
            || key.thread != input.thread
            || key.version != input.version
            || stored.contract.checks != input.checks
            || stored.contract.decision_refs != input.decision_refs
            || stored.contract.content_hashes != serde_json::json!(input.content_hashes)
            || crate::api::parse::<Vec<Obligation>>(&stored.obligations, "reading the contract")?
                != input.obligations
        {
            return Err(Error::Protocol {
                what: "reading the contract",
                detail: "the stored definition differs from the frozen contract".into(),
            });
        }
        Ok(true)
    }

    /// The files `stored` froze that the project folder no longer holds as
    /// they were frozen: changed, missing or unreadable.
    pub fn unpinned(&self, stored: &StoredContract) -> Result<Vec<Unpinned>> {
        Ok(frozen_files(stored)?
            .into_iter()
            .filter_map(|(check, f)| {
                let how = match hash_listed(&self.dir, &f.path) {
                    Ok(now) if now == f.sha256 => return None,
                    Ok(_) => "differs from the file frozen with the contract".to_owned(),
                    Err(why) => format!("was frozen with the contract and now {why}"),
                };
                Some(Unpinned {
                    check,
                    path: f.path,
                    how,
                })
            })
            .collect())
    }

    /// `/{tenant}/{project}/{thread}/{version}`, encoded.
    pub fn key_path(&self) -> String {
        use crate::api::segment;
        let c = &self.contract;
        format!(
            "/{}/{}/{}/{}",
            segment(&self.tenant),
            segment(&c.project),
            segment(&c.thread),
            c.version
        )
    }

    pub fn label(&self) -> String {
        let c = &self.contract;
        format!("{}/{}/{} v{}", self.tenant, c.project, c.thread, c.version)
    }
}

/// The key a frozen check carries when its contract says `parallel = true`.
const PARALLEL: &str = "parallel";
/// The key a frozen check carries when it lists files.
const FILES: &str = "files";

/// The checks a stored contract froze, and whether it froze them with
/// `parallel = true`: every one of them says so.
pub fn frozen_checks(stored: &StoredContract) -> Result<(Vec<Check>, bool)> {
    let frozen = read_frozen(stored)?;
    Ok((frozen.checks, frozen.parallel))
}

/// The files a stored contract froze, each with the id of the check that
/// lists it, in the contract's order.
pub fn frozen_files(stored: &StoredContract) -> Result<Vec<(String, FrozenFile)>> {
    Ok(read_frozen(stored)?.files)
}

/// What a stored contract's checks say.
struct Frozen {
    checks: Vec<Check>,
    parallel: bool,
    files: Vec<(String, FrozenFile)>,
}

fn read_frozen(stored: &StoredContract) -> Result<Frozen> {
    let what = "reading the frozen checks";
    let mut checks = stored.contract.checks.clone();
    let mut parallel = true;
    let mut files = Vec::new();
    for check in checks.as_array_mut().into_iter().flatten() {
        let id = check["id"].as_str().unwrap_or_default().to_owned();
        let Some(check) = check.as_object_mut() else {
            continue;
        };
        match check.remove(PARALLEL) {
            None => parallel = false,
            Some(Value::Bool(p)) => parallel &= p,
            Some(other) => {
                return Err(Error::Protocol {
                    what,
                    detail: format!("a check's `{PARALLEL}` is {other}, not true or false"),
                })
            }
        }
        // A frozen check holds each file with its hash; a [`Check`] only
        // lists the paths.
        if let Some(frozen) = check.remove(FILES) {
            let frozen: Vec<FrozenFile> = crate::api::parse(&frozen, what)?;
            let paths: Vec<&str> = frozen.iter().map(|f| f.path.as_str()).collect();
            check.insert(FILES.into(), paths.into());
            files.extend(frozen.into_iter().map(|f| (id.clone(), f)));
        }
    }
    Ok(Frozen {
        checks: crate::api::parse(&checks, what)?,
        parallel,
        files,
    })
}

/// The SHA-256, in hex, of the file a check lists as `path`, or why it has
/// none: it must be a regular file in the project folder `dir`, also after
/// every symbolic link on the way is followed.
pub(crate) fn hash_listed(dir: &Path, path: &str) -> std::result::Result<String, String> {
    use std::io::ErrorKind::NotFound;
    if let Some(problem) = listed_path_problem(path) {
        return Err(problem.into());
    }
    let root = dir
        .canonicalize()
        .map_err(|e| format!("cannot be found: the project folder cannot be read ({e})"))?;
    let real = dir.join(path).canonicalize().map_err(|e| match e.kind() {
        NotFound => "does not exist".to_owned(),
        _ => format!("cannot be read ({e})"),
    })?;
    if !real.starts_with(&root) {
        return Err("leaves the project folder through a symbolic link".into());
    }
    // Refuse a pipe or device before opening it. Opening a pipe can block.
    if !real.is_file() {
        return Err("is not a regular file".into());
    }
    let mut file = std::fs::File::open(&real).map_err(|e| format!("cannot be read ({e})"))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot be read ({e})"))?;
    if !meta.is_file() {
        return Err("is not a regular file".into());
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).map_err(|e| format!("cannot be read ({e})"))?;
    Ok(hex::encode(hash.finalize()))
}

/// Whether a contract file is a Markdown document: its name ends in `.md`.
pub fn is_document(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "md")
}

/// A line that opens a fenced code block: the fence's character and length.
/// Up to three spaces may come before it.
fn fence(line: &str) -> Option<(char, usize)> {
    let rest = line.trim_start_matches(' ');
    let c = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = rest.chars().take_while(|x| *x == c).count();
    // Backticks after a backtick fence make the line inline code, not a fence.
    let fenced =
        line.len() - rest.len() <= 3 && len >= 3 && !(c == '`' && rest[len..].contains('`'));
    fenced.then_some((c, len))
}

/// The contract in the Markdown document `text`: what its one
/// [`DOCUMENT_BLOCK`] block holds, after an empty line for each line of the
/// document before it, so a TOML error names the document's own line. Other
/// fenced blocks are skipped whole. An error says what is wrong with the
/// document, to follow its name.
fn document_block(text: &str) -> std::result::Result<String, String> {
    let mut found = Vec::new();
    // The open block's fence, and its text so far when it is the contract's.
    let mut open: Option<((char, usize), Option<String>)> = None;
    for (at, line) in text.split_inclusive('\n').enumerate() {
        let bare = line.trim_end();
        match &mut open {
            None => {
                if let Some(opened) = fence(bare) {
                    let ours = bare == DOCUMENT_BLOCK || bare == "```toml oss-verdict-contract";
                    open = Some((opened, ours.then(|| "\n".repeat(at + 1))));
                }
            }
            Some(((c, len), body)) => {
                let closes = bare.trim_start_matches(' ').chars().all(|x| x == *c)
                    && fence(bare).is_some_and(|(_, n)| n >= *len);
                if closes {
                    found.extend(body.take());
                    open = None;
                } else if let Some(body) = body {
                    body.push_str(line);
                }
            }
        }
    }
    if matches!(open, Some((_, Some(_)))) {
        return Err(format!(
            "its {DOCUMENT_BLOCK} block is not closed: no ``` line follows it"
        ));
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(format!(
            "holds no contract: a Markdown document's contract is its one block that opens \
             with the line {DOCUMENT_BLOCK}"
        )),
        n => Err(format!(
            "holds {n} {DOCUMENT_BLOCK} blocks: a Markdown document holds one contract"
        )),
    }
}

/// The change contracts in the project folder `dir`, as paths from it, in
/// the order of their folders' names. Files beside the folders are not
/// contracts; a folder without a contract is refused.
pub fn change_files(dir: &Path) -> Result<Vec<String>> {
    let root = if standing(dir)? == FILE {
        CHANGES
    } else {
        OLD_CHANGES
    };
    let changes = dir.join(root);
    let unreadable =
        |e: std::io::Error| Error::Local(format!("reading {}: {e}", changes.display()));
    let entries = match std::fs::read_dir(&changes) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(unreadable(e)),
    };
    let mut names = BTreeSet::new();
    for entry in entries {
        let entry = entry.map_err(unreadable)?;
        // A link to a folder counts as one.
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().into_string().map_err(|name| {
            Error::Usage(format!(
                "the change folder {root}/{} is not named in UTF-8",
                name.to_string_lossy()
            ))
        })?;
        names.insert(name);
    }
    let mut files = Vec::with_capacity(names.len());
    for name in names {
        let file = format!("{root}/{name}/{CHANGE_FILE}");
        if !dir.join(&file).is_file() {
            return Err(Error::Usage(format!(
                "{root}/{name} holds no {CHANGE_FILE}. Every folder there is one change's \
                 contract: add its contract, or remove the folder."
            )));
        }
        files.push(file);
    }
    Ok(files)
}

/// Whether `path`, from the project folder with `/`, is where a contract
/// lives: the standing one, or a change's.
pub fn is_contract_path(path: &str) -> bool {
    path == FILE
        || path == OLD_FILE
        || path
            .strip_prefix(CHANGES)
            .or_else(|| path.strip_prefix(OLD_CHANGES))
            .and_then(|rest| rest.strip_prefix('/'))
            .and_then(|rest| rest.strip_suffix(CHANGE_FILE))
            .and_then(|name| name.strip_suffix('/'))
            .is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

/// Refuse a contract file that is named twice among `paths`: by the same
/// path or, with `on_disk`, by two paths to one file.
pub fn named_once(paths: &[PathBuf], on_disk: bool) -> Result<()> {
    // A file that cannot be found is told apart by its path as given; reading it says why.
    let file = |path: &PathBuf| match std::fs::canonicalize(path) {
        Ok(file) if on_disk => file,
        _ => path.clone(),
    };
    let mut seen: Vec<(PathBuf, &PathBuf)> = Vec::with_capacity(paths.len());
    for path in paths {
        let file = file(path);
        if let Some((_, first)) = seen.iter().find(|(seen, _)| *seen == file) {
            return Err(Error::Usage(format!(
                "{} and {} are the same contract file. Pass each contract once.",
                first.display(),
                path.display()
            )));
        }
        seen.push((file, path));
    }
    Ok(())
}

/// Refuse two contracts for one project and thread: they would be versions
/// of each other, and only one could be frozen under a version.
pub fn distinct(all: &[Project]) -> Result<()> {
    let mut seen: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    for p in all {
        let key = (p.contract.project.as_str(), p.contract.thread.as_str());
        if let Some(first) = seen.insert(key, &p.file) {
            return Err(Error::Usage(format!(
                "{first} and {} are both for project `{}`, thread `{}`. Give each contract a \
                 thread of its own.",
                p.file, key.0, key.1
            )));
        }
    }
    Ok(())
}

/// With `--base REV`: every contract REV holds must still be judged. `base`
/// is REV's contract files, `(path from the project folder, text)` each.
/// The project folder `dir` must hold each one byte for byte, or as a higher
/// `version` of the same project and thread (which `run` then requires to be
/// frozen, as it does every contract). Otherwise the work could delete or
/// weaken a contract it is judged by.
pub fn still_judged(dir: &Path, rev: &str, base: &[(String, String)]) -> Result<()> {
    let refuse = |path: &str, why: String| {
        Error::Usage(format!(
            "{path} {why}. Restore the contract from {rev}. For an approved change, increase \
             `version` and run `{} freeze --all`. No check ran and nothing was recorded.",
            crate::command::name()
        ))
    };
    let previous = standing_in(base.iter().map(|(p, _)| p.as_str()))?;
    let current = standing(dir)?;
    for (path, was) in base {
        // Match the same relative file across a directory rename. All
        // existing checks on the contents and version still apply.
        let target = if current == previous {
            dir.join(path)
        } else {
            let folder = if current == FILE { ROOT } else { OLD_ROOT };
            let (_, rest) = path
                .split_once('/')
                .ok_or_else(|| refuse(path, "has no folder".into()))?;
            dir.join(folder).join(rest)
        };
        let now = match std::fs::read(target) {
            Ok(now) => now,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(refuse(path, format!("is in {rev} and is missing here")))
            }
            Err(e) => return Err(refuse(path, format!("cannot be read ({e})"))),
        };
        if now == was.as_bytes() {
            continue;
        }
        let differs = format!("differs from the one in {rev}");
        let now = std::str::from_utf8(&now)
            .map_err(|_| "is not UTF-8".to_owned())
            .and_then(ContractFile::parse)
            .map_err(|e| refuse(path, format!("{differs} and cannot be read: {e}")))?;
        // A contract REV holds that cannot be read has no version to rise
        // above.
        let was = ContractFile::parse(was).map_err(|e| {
            refuse(
                path,
                format!("{differs}, whose contract cannot be read: {e}"),
            )
        })?;
        if (&now.project, &now.thread) != (&was.project, &was.thread) {
            return Err(refuse(
                path,
                format!(
                    "{differs} and names another contract ({}/{}, not {}/{})",
                    now.project, now.thread, was.project, was.thread
                ),
            ));
        }
        if now.version <= was.version {
            return Err(refuse(
                path,
                format!(
                    "{differs} without a higher `version` (it is {}, and {} there)",
                    now.version, was.version
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust_template() -> String {
        crate::init::template(crate::init::Kind::Rust, "my-project")
    }

    fn template() -> Project {
        Project {
            dir: PathBuf::from("."),
            tenant: "local".into(),
            contract: ContractFile::parse(&rust_template()).unwrap(),
            file: FILE.into(),
            source: None,
        }
    }

    #[test]
    fn contract_files_are_strict_and_stable() {
        // Every default is frozen explicitly, so a later change to a default
        // cannot change what an existing contract means. (The templates'
        // digests are pinned in init.rs.)
        let p = template();
        assert_eq!(
            serde_json::to_value(&p.contract.checks).unwrap(),
            serde_json::json!([
                {
                    "id": "tests", "run": "cargo test",
                    "expect": "test result: ok", "timeout_secs": 600,
                },
                {
                    "id": "has-tests", "run": "cargo test -q -- --list | grep -q ': test$'",
                    "timeout_secs": 600,
                },
            ]),
            "every timeout is frozen explicitly"
        );

        let base = "project = \"p\"\nthread = \"t\"\nversion = 1\n";
        let ok = "[[check]]\nid = \"c\"\nrun = \"true\"\n[[obligation]]\nid = \"o\"\nclaim = \"x\"\nfalsifier = \"y\"\ncheck = \"c\"\n";
        assert!(ContractFile::parse(&format!("{base}{ok}")).is_ok());
        let mut bad: Vec<(String, &str)> = Vec::new();
        for key in ["", ".", "..", "a/b", "a\tb"] {
            bad.push((
                base.replace("\"p\"", &format!("{key:?}")) + ok,
                "unsafe project",
            ));
            bad.push((
                base.replace("\"t\"", &format!("{key:?}")) + ok,
                "unsafe thread",
            ));
        }
        bad.extend([
            (format!("tenant = \"x\"\n{base}{ok}"), "tenant in the file"),
            (
                format!("{base}{}", ok.replace("\"true\"", "\"\"")),
                "empty run",
            ),
            (
                format!("{base}{}", ok.replace("check = \"c\"", "check = \"d\"")),
                "unknown check",
            ),
            (
                format!(
                    "{base}{}",
                    ok.replace("falsifier = \"y\"", "falsifier = \"\"")
                ),
                "empty falsifier",
            ),
            (
                format!("{base}{ok}mandatory = false\n"),
                "nothing mandatory",
            ),
            (
                format!("{base}{ok}min_confidence = 0.5\n"),
                "min_confidence",
            ),
            (
                format!(
                    "{base}{}",
                    ok.replace("run = \"true\"", "run = \"true\"\ntimeout_secs = 0")
                ),
                "zero timeout",
            ),
            (
                format!(
                    "{base}{}",
                    ok.replace("run = \"true\"", "run = \"true\"\nexpect = \"\"")
                ),
                "empty expect",
            ),
        ]);
        for (text, why) in bad {
            assert!(
                ContractFile::parse(&text).is_err(),
                "{why} was accepted:\n{text}"
            );
        }
        for tenant in ["", "..", "a/b"] {
            let dir = crate::private_temp_dir("ov-contract-").unwrap();
            std::fs::create_dir_all(dir.path().join(".verdict")).unwrap();
            std::fs::write(dir.path().join(FILE), rust_template()).unwrap();
            assert!(
                Project::load(dir.path(), tenant).is_err(),
                "tenant {tenant:?}"
            );
        }
    }

    #[test]
    fn listed_files_are_frozen_with_their_hashes_and_only_when_listed() {
        let dir = crate::private_temp_dir("ov-contract-files-").unwrap();
        std::fs::write(dir.path().join("s.sh"), "abc").unwrap();
        std::fs::write(dir.path().join("t.sh"), "").unwrap();
        let text = |on_check: &str| {
            format!(
                "project = \"flag\"\nthread = \"main\"\nversion = 1\n\n[[check]]\nid = \"a\"\n\
                 run = \"true\"\n{on_check}\n[[obligation]]\nid = \"a\"\nclaim = \"a passes\"\n\
                 falsifier = \"a fails\"\ncheck = \"a\"\nkind = \"outcome\"\n\
                 origin = \"maintainer_request\"\n"
            )
        };
        let project = |on_check: &str| {
            Project::from_text(dir.path(), &text(on_check), FILE, "local").unwrap()
        };
        let stored = |p: &Project| StoredContract {
            id: 1,
            contract: oss_verdict_store::NewContract {
                key: oss_verdict_store::ContractKey {
                    tenant: p.tenant.clone(),
                    project: p.contract.project.clone(),
                    thread: p.contract.thread.clone(),
                    version: p.contract.version,
                },
                digest: p.digest().unwrap(),
                author_model: p.contract.author.clone(),
                checks: p.input().unwrap().checks,
                decision_refs: Vec::new(),
                content_hashes: serde_json::json!({}),
            },
            obligations: serde_json::json!(p.contract.obligations()),
            frozen_at: Default::default(),
        };

        // No files, or an empty list: the digest of before `files` existed
        // (the one `parallel_is_frozen_only_when_true` pins).
        let before = "sha256:b33dd7cfef8c8d870ac0e86a38556531aa47680fde0139cd07bc65a86b90e6f7";
        for on_check in ["", "files = []\n"] {
            let p = project(on_check);
            assert_eq!(p.digest().unwrap(), before, "{on_check:?}");
            assert!(frozen_files(&stored(&p)).unwrap().is_empty());
        }

        // Listed: each path with its SHA-256, in the order listed.
        let p = project("files = [\"t.sh\", \"s.sh\"]\n");
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let nothing = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(
            p.input().unwrap().checks,
            serde_json::json!([{
                "id": "a", "run": "true", "timeout_secs": 600,
                "files": [
                    {"path": "t.sh", "sha256": nothing},
                    {"path": "s.sh", "sha256": abc},
                ],
            }])
        );
        assert_ne!(p.digest().unwrap(), before);
        let frozen = stored(&p);
        let (checks, parallel) = frozen_checks(&frozen).unwrap();
        assert_eq!((checks, parallel), (p.contract.checks.clone(), false));
        assert!(p.matches(&frozen).unwrap());
        assert_eq!(p.unpinned(&frozen).unwrap(), []);

        // A changed file changes the digest the file freezes to. The
        // contract file is still the one frozen; the file is what differs.
        std::fs::write(dir.path().join("s.sh"), "abd").unwrap();
        assert_ne!(p.digest().unwrap(), frozen.contract.digest);
        assert!(p.matches(&frozen).unwrap());
        let unpinned = p.unpinned(&frozen).unwrap();
        assert_eq!(unpinned.len(), 1);
        assert_eq!(
            (unpinned[0].check.as_str(), unpinned[0].path.as_str()),
            ("a", "s.sh")
        );
        std::fs::remove_file(dir.path().join("s.sh")).unwrap();
        assert!(p.unpinned(&frozen).unwrap()[0]
            .how
            .contains("does not exist"));
        assert!(p.input().is_err() && p.digest().is_err());

        // Listing other files, or none, is another contract file.
        for on_check in ["", "files = [\"t.sh\"]\n", "files = [\"s.sh\", \"t.sh\"]\n"] {
            assert!(!project(on_check).matches(&frozen).unwrap(), "{on_check:?}");
        }
        assert!(!p.matches(&stored(&project(""))).unwrap());

        // A frozen record that says something else about its files is not read.
        let mut odd = frozen.clone();
        odd.contract.checks[0]["files"] = serde_json::json!(["s.sh"]);
        assert!(frozen_checks(&odd).is_err() && frozen_files(&odd).is_err());
    }

    #[test]
    fn a_markdown_document_holds_its_contract_in_one_block() {
        let toml = rust_template();
        let doc = |blocks: &[&str]| {
            let mut text = String::from("# Scope\n\nWhat is built.\n\n```toml\nx = 1\n```\n");
            for block in blocks {
                text += &format!("\n{DOCUMENT_BLOCK}\n{block}```\n\nMore.\n");
            }
            text
        };
        let load = |text: &str| Project::from_document(Path::new("."), text, "scope.md", "local");
        // The block is the contract file: the same digest, and the document's hash.
        let text = doc(&[&toml]);
        let p = load(&text).unwrap();
        assert_eq!(p.digest().unwrap(), template().digest().unwrap());
        assert_eq!(p.source, Some(hex::encode(Sha256::digest(text.as_bytes()))));
        assert_eq!(template().source, None);
        // CRLF line ends, and a block inside a longer fence, which is not one.
        let crlf = load(&text.replace('\n', "\r\n")).unwrap();
        assert_eq!(crlf.digest().unwrap(), p.digest().unwrap());
        let quoted = format!("````md\n{DOCUMENT_BLOCK}\nnot = \"it\"\n```\n````\n{text}");
        assert_eq!(
            load(&quoted).unwrap().digest().unwrap(),
            p.digest().unwrap()
        );
        // A TOML error names the document's line: `x` is on line 10.
        let e = load(&doc(&["x = \n"])).unwrap_err().to_string();
        assert!(e.starts_with("scope.md: ") && e.contains("line 10"), "{e}");
        for (text, why) in [
            (doc(&[]), "holds no contract"),
            (doc(&[&toml, &toml]), "holds 2 "),
            (format!("{DOCUMENT_BLOCK}\n{toml}"), "is not closed"),
            (
                format!("{DOCUMENT_BLOCK} \n{toml}```\n```toml oss-verdict-contract x\n```\n"),
                "",
            ),
        ] {
            match load(&text) {
                Err(Error::Usage(e)) if why.is_empty() => panic!("{e}"),
                Err(Error::Usage(e)) => {
                    assert!(e.starts_with("scope.md: ") && e.contains(why), "{e}");
                    assert_eq!(e.lines().count(), 1, "{e}");
                }
                Ok(_) => assert!(why.is_empty(), "accepted: {why}"),
                Err(e) => panic!("{e}"),
            }
        }
        assert!(is_document(Path::new("docs/scope.md")));
        assert!(!is_document(Path::new("contract.toml")) && !is_document(Path::new("md")));
    }

    #[test]
    fn several_contract_files_are_each_a_contract_named_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, thread: &str| {
            let toml =
                rust_template().replace("thread = \"main\"", &format!("thread = \"{thread}\""));
            assert!(
                toml.contains(thread),
                "the template has no thread to replace"
            );
            let path = dir.path().join(name);
            let text = if is_document(&path) {
                format!("# Doc\n\n{DOCUMENT_BLOCK}\n{toml}```\n")
            } else {
                toml
            };
            std::fs::write(&path, text).unwrap();
            path
        };
        let (scope, decision, plain) = (
            file("scope.md", "scope"),
            file("decision.md", "decision"),
            file("plain.toml", "plain"),
        );
        let load = |paths: &[&PathBuf]| {
            let paths: Vec<PathBuf> = paths.iter().map(|p| (*p).clone()).collect();
            Project::load_each(dir.path(), &paths, "local")
        };
        // In the order given, each as it loads alone.
        let all = load(&[&decision, &plain, &scope]).unwrap();
        let threads: Vec<&str> = all.iter().map(|p| p.contract.thread.as_str()).collect();
        assert_eq!(threads, ["decision", "plain", "scope"]);
        for (p, path) in all.iter().zip([&decision, &plain, &scope]) {
            let alone = Project::load_from(dir.path(), path, "local").unwrap();
            assert_eq!(p.digest().unwrap(), alone.digest().unwrap());
            assert_eq!((&p.source, &p.file), (&alone.source, &alone.file));
            assert_eq!(p.source.is_some(), is_document(path));
        }
        // What refused the files, which names every one of `named`.
        let refused = |paths: &[&PathBuf], named: &[&PathBuf], why: &str| match load(paths) {
            Err(Error::Usage(e)) => {
                assert!(e.contains(why), "{e}");
                for path in named {
                    assert!(e.contains(&path.display().to_string()), "{e}");
                }
            }
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("accepted: {why}"),
        };
        // The same file twice, also by another path to it.
        refused(&[&scope, &scope], &[&scope], "same contract file");
        let again = dir.path().join(".").join("scope.md");
        refused(&[&scope, &again], &[&scope, &again], "same contract file");
        // Two files for one project and thread.
        let copy = file("copy.md", "scope");
        refused(&[&scope, &copy], &[&scope, &copy], "thread `scope`");
        // One bad file refuses them all.
        let empty = dir.path().join("empty.md");
        std::fs::write(&empty, "# Nothing\n").unwrap();
        refused(&[&scope, &empty], &[&empty], "holds no contract");
        let missing = dir.path().join("missing.md");
        refused(&[&scope, &missing], &[&missing], "cannot read");
    }

    #[test]
    fn contracts_live_at_the_standing_path_and_one_folder_per_change() {
        for path in [FILE, ".verdict/changes/one/contract.toml"] {
            assert!(is_contract_path(path), "{path}");
        }
        for path in [
            ".verdict/changes/contract.toml",
            ".verdict/changes//contract.toml",
            ".verdict/changes/one/two/contract.toml",
            ".verdict/changes/one/check.sh",
            ".verdict/changesone/contract.toml",
            ".verdict/other.toml",
            "contract.toml",
        ] {
            assert!(!is_contract_path(path), "{path}");
        }
    }

    #[test]
    fn a_decision_ref_is_an_opaque_label() {
        // A decision record's id (such as a UUID), an ADR path or a URL: each
        // is frozen as written.
        for decision in [
            "0190f3a2-7c1e-7b4d-9f6a-2b8c4d5e6f70",
            "docs/adr/0007-redact-logs.md",
            "https://example.com/decisions/7",
        ] {
            let text = format!(
                "project = \"p\"\nthread = \"t\"\nversion = 1\n[[check]]\nid = \"c\"\n\
                 run = \"true\"\n[[obligation]]\nid = \"o\"\nclaim = \"x\"\nfalsifier = \"y\"\n\
                 check = \"c\"\ndecision_ref = \"{decision}\"\n"
            );
            let c = ContractFile::parse(&text).unwrap();
            assert_eq!(c.obligations()[0].decision_ref.as_deref(), Some(decision));
        }
    }

    #[test]
    fn limitations_are_a_string_or_a_list_of_strings() {
        let with = |limitations: &str| {
            let text = format!(
                "project = \"p\"\nthread = \"t\"\nversion = 1\n[[check]]\nid = \"c\"\n\
                 run = \"true\"\n[[obligation]]\nid = \"o\"\nclaim = \"x\"\n\
                 falsifier = \"y\"\ncheck = \"c\"\n{limitations}"
            );
            ContractFile::parse(&text).map(|contract| Project {
                dir: PathBuf::from("."),
                tenant: "local".into(),
                contract,
                file: FILE.into(),
                source: None,
            })
        };
        let digest = |limitations: &str| with(limitations).unwrap().digest().unwrap();
        // A list is its strings joined with "; ": the same contract.
        let list = with("limitations = [\"x one\", \"y two\"]\n").unwrap();
        assert_eq!(list.contract.obligations()[0].limitations, "x one; y two");
        assert_eq!(
            list.digest().unwrap(),
            digest("limitations = \"x one; y two\"\n")
        );
        assert_eq!(
            digest("limitations = [\"only\"]\n"),
            digest("limitations = \"only\"\n")
        );
        // A string is taken as it is, an empty one too.
        assert_eq!(digest("limitations = \"\"\n"), digest(""));
        for bad in ["[]", "[1]", "[\"x\", \"\"]", "[[\"x\"]]", "1", "true"] {
            let err = with(&format!("limitations = {bad}\n")).unwrap_err();
            assert!(
                err.contains("limitations") && err.contains("a string or a list of"),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn inputs_are_frozen_as_listed_and_only_when_declared() {
        let text = |inputs: &str| {
            format!(
                "project = \"flag\"\nthread = \"main\"\nversion = 1\n\n[[check]]\nid = \"a\"\n\
                 run = \"true\"\n{inputs}\n[[obligation]]\nid = \"a\"\nclaim = \"a passes\"\n\
                 falsifier = \"a fails\"\ncheck = \"a\"\nkind = \"outcome\"\n\
                 origin = \"maintainer_request\"\n"
            )
        };
        let project =
            |inputs: &str| Project::from_text(Path::new("."), &text(inputs), "t", "local");
        let stored = |p: &Project| StoredContract {
            id: 1,
            contract: oss_verdict_store::NewContract {
                key: oss_verdict_store::ContractKey {
                    tenant: p.tenant.clone(),
                    project: p.contract.project.clone(),
                    thread: p.contract.thread.clone(),
                    version: p.contract.version,
                },
                digest: p.digest().unwrap(),
                author_model: p.contract.author.clone(),
                checks: p.input().unwrap().checks,
                decision_refs: Vec::new(),
                content_hashes: serde_json::json!({}),
            },
            obligations: serde_json::json!(p.contract.obligations()),
            frozen_at: Default::default(),
        };

        // Without inputs, or with none listed, the contract freezes as it
        // did before `inputs` existed: this is the digest of that time.
        let before = "sha256:b33dd7cfef8c8d870ac0e86a38556531aa47680fde0139cd07bc65a86b90e6f7";
        for inputs in ["", "inputs = []\n"] {
            let p = project(inputs).unwrap();
            assert_eq!(p.digest().unwrap(), before, "{inputs:?}");
        }

        // Declared, they are frozen as written, in the file's order, and
        // nothing has to exist under them yet.
        let p = project("inputs = [\"src\", \"docs/guide.md\", \"not/here/yet/\"]\n").unwrap();
        assert_ne!(p.digest().unwrap(), before);
        assert_eq!(
            p.input().unwrap().checks,
            serde_json::json!([{
                "id": "a", "run": "true", "timeout_secs": 600,
                "inputs": ["src", "docs/guide.md", "not/here/yet/"],
            }])
        );
        let frozen = stored(&p);
        assert!(p.matches(&frozen).unwrap());
        let (checks, _) = frozen_checks(&frozen).unwrap();
        assert_eq!(checks, p.contract.checks);

        // Edited inputs are another contract.
        for edited in [
            "",
            "inputs = [\"src\"]\n",
            "inputs = [\"docs/guide.md\", \"src\"]\n",
        ] {
            assert!(
                !project(edited).unwrap().matches(&frozen).unwrap(),
                "{edited:?}"
            );
        }

        // Only paths that stay in the project folder, each name spelled out.
        for (bad, why) in [
            ("[\"/etc\"]", "is absolute"),
            ("[\"../a\"]", "holds `.`, `..` or a drive"),
            ("[\"a/../../x\"]", "holds `.`, `..` or a drive"),
            ("[\"./a\"]", "holds `.`, `..` or a drive"),
            ("[\"\"]", "is empty"),
            ("[\"a//b\"]", "holds an empty name"),
            ("[\"a//\"]", "holds an empty name"),
            ("[\"a\\\\b\"]", "write it with `/`"),
            ("\"a\"", "inputs"),
            ("[1]", "inputs"),
        ] {
            let e = project(&format!("inputs = {bad}\n"))
                .unwrap_err()
                .to_string();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    #[test]
    fn parallel_is_frozen_only_when_true() {
        let text = |top: &str| {
            format!(
                "project = \"flag\"\nthread = \"main\"\nversion = 1\n{top}\n[[check]]\nid = \"a\"\n\
                 run = \"true\"\n\n[[obligation]]\nid = \"a\"\nclaim = \"a passes\"\n\
                 falsifier = \"a fails\"\ncheck = \"a\"\nkind = \"outcome\"\n\
                 origin = \"maintainer_request\"\n"
            )
        };
        let load = |text: &str| Project::from_text(Path::new("."), text, "t", "local");
        let project = |top: &str| load(&text(top));
        let stored = |p: &Project| StoredContract {
            id: 1,
            contract: oss_verdict_store::NewContract {
                key: oss_verdict_store::ContractKey {
                    tenant: p.tenant.clone(),
                    project: p.contract.project.clone(),
                    thread: p.contract.thread.clone(),
                    version: p.contract.version,
                },
                digest: p.digest().unwrap(),
                author_model: p.contract.author.clone(),
                checks: p.input().unwrap().checks,
                decision_refs: Vec::new(),
                content_hashes: serde_json::json!({}),
            },
            obligations: serde_json::json!([]),
            frozen_at: Default::default(),
        };

        // Without it, or with `parallel = false`, the contract freezes as it
        // did before `parallel` existed: this is the digest of that time.
        let before = "sha256:b33dd7cfef8c8d870ac0e86a38556531aa47680fde0139cd07bc65a86b90e6f7";
        for top in ["", "parallel = false\n"] {
            let p = project(top).unwrap();
            assert!(!p.contract.parallel);
            assert_eq!(p.digest().unwrap(), before, "{top:?}");
            assert_eq!(
                p.input().unwrap().checks,
                serde_json::json!([{"id": "a", "run": "true", "timeout_secs": 600}])
            );
            let (checks, parallel) = frozen_checks(&stored(&p)).unwrap();
            assert_eq!((checks, parallel), (p.contract.checks.clone(), false));
        }

        // With it, every frozen check says so, which changes the digest, and
        // the frozen record alone says the checks may run at once.
        let p = project("parallel = true\n").unwrap();
        assert!(p.contract.parallel);
        assert_ne!(p.digest().unwrap(), before);
        assert_eq!(
            p.input().unwrap().checks,
            serde_json::json!([
                {"id": "a", "run": "true", "timeout_secs": 600, "parallel": true}
            ])
        );
        let frozen = stored(&p);
        assert!(!project("").unwrap().matches(&frozen).unwrap());
        let (checks, parallel) = frozen_checks(&frozen).unwrap();
        assert_eq!((checks, parallel), (p.contract.checks.clone(), true));

        // A record where not every check says so runs one at a time, and one
        // that says something else is not read.
        let mut mixed = frozen.clone();
        mixed.contract.checks = serde_json::json!([
            {"id": "a", "run": "true", "timeout_secs": 600, "parallel": true},
            {"id": "b", "run": "true", "timeout_secs": 600},
        ]);
        assert!(!frozen_checks(&mixed).unwrap().1);
        mixed.contract.checks[1]["parallel"] = "yes".into();
        assert!(frozen_checks(&mixed).is_err());

        // Only a boolean, and only at the top of the file.
        for top in ["parallel = \"yes\"\n", "parallel = 1\n"] {
            let e = project(top).unwrap_err().to_string();
            assert!(e.contains("parallel"), "{top:?}: {e}");
        }
        let on_a_check = text("").replace("run = \"true\"", "run = \"true\"\nparallel = true");
        assert!(load(&on_a_check).is_err());
    }
}
