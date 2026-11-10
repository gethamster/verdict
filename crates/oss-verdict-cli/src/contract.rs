//! The contract file, `.oss-verdict/contract.toml`: checks (commands that
//! produce evidence) and the obligations they prove.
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
use std::collections::{BTreeMap, HashSet};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

pub const FILE: &str = ".oss-verdict/contract.toml";

/// A parsed and validated contract file. [`ContractFile::parse`] is the only
/// way to make one.
#[derive(Debug, Clone)]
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
/// [`Project::input`] for what `parallel = true` adds).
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
    /// Always frozen explicitly, so the default can never change a frozen
    /// contract.
    #[serde(default = "default_timeout")]
    pub timeout_secs: NonZeroU64,
}

#[derive(Debug, Clone, Deserialize)]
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
    #[serde(default)]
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

impl ContractFile {
    /// Parse and validate.
    pub fn parse(text: &str) -> std::result::Result<Self, String> {
        let r: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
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
}

impl Project {
    pub fn load(dir: &Path, tenant: &str) -> Result<Self> {
        Self::load_from(dir, &dir.join(FILE), tenant)
    }

    /// A project whose contract file lives elsewhere.
    pub fn load_from(dir: &Path, path: &Path, tenant: &str) -> Result<Self> {
        segment_ok("tenant", tenant).map_err(Error::Usage)?;
        let text = std::fs::read_to_string(path).map_err(|e| {
            Error::Usage(format!(
                "cannot read {}: {e}. Create one with `oss-verdict init`.",
                path.display()
            ))
        })?;
        Self::from_text(dir, &text, &path.display().to_string(), tenant)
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
        })
    }

    /// The contract as the schema digests it. The service keeps the checks
    /// as it is given them, so `parallel = true` is frozen there: as
    /// `"parallel": true` on every check (a contract has at least one).
    /// Without it nothing is added, so the contract freezes as it did before
    /// `parallel` existed.
    pub fn input(&self) -> ContractInput {
        let c = &self.contract;
        let mut checks = serde_json::to_value(&c.checks).expect("checks serialize");
        if c.parallel {
            for check in checks.as_array_mut().into_iter().flatten() {
                check[PARALLEL] = true.into();
            }
        }
        ContractInput {
            tenant: self.tenant.clone(),
            project: c.project.clone(),
            thread: c.thread.clone(),
            version: c.version,
            checks,
            obligations: c.obligations(),
            decision_refs: c.decision_refs.clone(),
            content_hashes: BTreeMap::new(),
        }
    }

    /// The body of `POST /v1/contracts`.
    pub fn freeze_request(&self) -> FreezeRequest {
        FreezeRequest {
            input: self.input(),
            author_model: self.contract.author.clone(),
        }
    }

    /// The digest this file freezes to.
    pub fn digest(&self) -> Result<String> {
        contract_digest(&self.input()).map_err(|e| Error::Usage(format!("{FILE}: {e}")))
    }

    /// Whether `stored` is exactly the contract this file freezes to.
    pub fn matches(&self, stored: &StoredContract) -> Result<bool> {
        Ok(stored.contract.digest == self.digest()?)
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

/// The checks a stored contract froze, and whether it froze them with
/// `parallel = true`: every one of them says so.
pub fn frozen_checks(stored: &StoredContract) -> Result<(Vec<Check>, bool)> {
    let what = "reading the frozen checks";
    let mut checks = stored.contract.checks.clone();
    let mut parallel = true;
    for check in checks.as_array_mut().into_iter().flatten() {
        match check.as_object_mut().and_then(|c| c.remove(PARALLEL)) {
            None => parallel = false,
            Some(Value::Bool(p)) => parallel &= p,
            Some(other) => {
                return Err(Error::Protocol {
                    what,
                    detail: format!("a check's `{PARALLEL}` is {other}, not true or false"),
                })
            }
        }
    }
    Ok((crate::api::parse(&checks, what)?, parallel))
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
            std::fs::create_dir_all(dir.path().join(".oss-verdict")).unwrap();
            std::fs::write(dir.path().join(FILE), rust_template()).unwrap();
            assert!(
                Project::load(dir.path(), tenant).is_err(),
                "tenant {tenant:?}"
            );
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
                checks: p.input().checks,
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
                p.input().checks,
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
            p.input().checks,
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
