//! The contract file, `.oss-verdict/contract.toml`: checks (commands that
//! produce evidence) and the obligations they prove.

use crate::{Error, Result};
use oss_verdict_schema::obligation::{
    EvidenceRequirement, Obligation, ObligationKind, ObligationOrigin,
};
use oss_verdict_store::StoredContract;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const FILE: &str = ".oss-verdict/contract.toml";

const DEFAULT_TIMEOUT_SECS: u64 = 600;

/// A parsed and validated contract file. Build one with [`ContractFile::parse`].
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractFile {
    #[serde(default = "default_tenant")]
    pub tenant: String,
    pub project: String,
    pub thread: String,
    /// Bump this to freeze any change to the checks, obligations or
    /// decision_refs.
    pub version: u32,
    /// Who wrote the obligations: a person or a model id.
    #[serde(default = "default_author")]
    pub author: String,
    #[serde(default)]
    pub decision_refs: Vec<String>,
    #[serde(rename = "check", default)]
    pub checks: Vec<Check>,
    #[serde(rename = "obligation", default)]
    pub obligations: Vec<ObligationSpec>,
}

/// A command whose result is evidence. It runs with `sh -c` in the project
/// directory. Serialized exactly as it is frozen with the contract.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub run: String,
    /// Text that must appear in the output for a pass, so a command that
    /// exits 0 without doing the work (for example running zero tests) fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<String>,
    #[serde(
        default = "default_timeout",
        skip_serializing_if = "is_default_timeout"
    )]
    pub timeout_secs: u64,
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
}

fn default_tenant() -> String {
    "local".into()
}
fn default_author() -> String {
    "unspecified".into()
}
fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}
fn is_default_timeout(t: &u64) -> bool {
    *t == DEFAULT_TIMEOUT_SECS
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

/// A directory with a contract file.
#[derive(Debug, Clone)]
pub struct Project {
    pub dir: PathBuf,
    pub contract: ContractFile,
}

impl Project {
    pub fn load(dir: &Path) -> Result<Self> {
        Self::load_from(dir, &dir.join(FILE))
    }

    /// A project whose contract file lives elsewhere.
    pub fn load_from(dir: &Path, path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            Error::Usage(format!(
                "cannot read {}: {e}. Create one with `oss-verdict init`.",
                path.display()
            ))
        })?;
        let contract = ContractFile::parse(&text)
            .map_err(|e| Error::Usage(format!("{}: {e}", path.display())))?;
        Ok(Self {
            dir: dir.to_owned(),
            contract,
        })
    }
}

impl ContractFile {
    /// Parse and validate. Every `ContractFile` the CLI uses comes from here.
    pub fn parse(text: &str) -> std::result::Result<Self, String> {
        let c: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        c.validate()?;
        Ok(c)
    }

    fn validate(&self) -> std::result::Result<(), String> {
        for (what, v) in [
            ("tenant", &self.tenant),
            ("project", &self.project),
            ("thread", &self.thread),
        ] {
            if v.trim().is_empty() {
                return Err(format!("`{what}` must not be empty"));
            }
        }
        let mut checks = HashSet::new();
        for c in &self.checks {
            if c.id.trim().is_empty() || c.run.trim().is_empty() {
                return Err("every check needs an `id` and a `run` command".into());
            }
            if !checks.insert(c.id.as_str()) {
                return Err(format!("check `{}` is defined twice", c.id));
            }
            if c.timeout_secs == 0 {
                return Err(format!("check `{}` needs a timeout above 0", c.id));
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
            if o.id.trim().is_empty() || o.claim.trim().is_empty() {
                return Err("every obligation needs an `id` and a `claim`".into());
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
        Ok(())
    }

    /// The check an obligation names.
    pub fn check(&self, id: &str) -> Result<&Check> {
        self.checks
            .iter()
            .find(|c| c.id == id)
            .ok_or_else(|| Error::Usage(format!("{FILE}: check `{id}` is not defined")))
    }

    pub fn obligations(&self) -> Vec<Obligation> {
        self.obligations
            .iter()
            .map(|o| Obligation {
                id: o.id.clone(),
                claim: o.claim.clone(),
                kind: o.kind,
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
                origin: o.origin,
            })
            .collect()
    }

    /// The body of `POST /v1/contracts`.
    pub fn freeze_body(&self) -> Value {
        json!({
            "tenant": self.tenant, "project": self.project, "thread": self.thread,
            "version": self.version, "checks": self.checks,
            "obligations": self.obligations(), "decision_refs": self.decision_refs,
            "content_hashes": {}, "author_model": self.author,
        })
    }

    /// Whether `stored` froze exactly this file's checks, obligations and
    /// decision_refs.
    pub fn matches(&self, stored: &StoredContract) -> bool {
        stored.contract.checks == json!(self.checks)
            && stored.obligations == json!(self.obligations())
            && stored.contract.decision_refs == self.decision_refs
    }

    /// `/{tenant}/{project}/{thread}/{version}`, encoded.
    pub fn key_path(&self) -> String {
        use crate::api::segment;
        format!(
            "/{}/{}/{}/{}",
            segment(&self.tenant),
            segment(&self.project),
            segment(&self.thread),
            self.version
        )
    }
}

/// The file `oss-verdict init` writes.
pub const TEMPLATE: &str = r#"# oss-verdict contract. It is frozen the first time it is run against a
# store that keeps records; to change it afterwards, bump `version`.
project = "my-project"
thread = "main"
version = 1
author = "you"

[[check]]
id = "tests"
run = "cargo test"
expect = "test result: ok"   # must appear in the output for a pass

[[obligation]]
id = "tests-pass"
claim = "The test suite passes."
falsifier = "any test fails"
check = "tests"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_is_a_valid_contract() {
        let c = ContractFile::parse(TEMPLATE).unwrap();
        assert_eq!(c.obligations().len(), 1);
    }

    #[test]
    fn checks_freeze_minimally() {
        let c = ContractFile::parse(TEMPLATE).unwrap();
        assert_eq!(
            json!(c.checks),
            json!([{"id": "tests", "run": "cargo test", "expect": "test result: ok"}])
        );
    }

    #[test]
    fn invalid_contracts_are_refused() {
        let base = "project = \"p\"\nthread = \"t\"\nversion = 1\n";
        let ok = "[[check]]\nid = \"c\"\nrun = \"true\"\n[[obligation]]\nid = \"o\"\nclaim = \"x\"\nfalsifier = \"y\"\ncheck = \"c\"\n";
        assert!(ContractFile::parse(&format!("{base}{ok}")).is_ok());
        for (bad, why) in [
            (
                format!("{}{ok}", base.replace("\"p\"", "\"\"")),
                "empty project",
            ),
            (
                format!("{base}{}", ok.replace("\"true\"", "\"\"")),
                "empty run",
            ),
            (
                format!("{base}{}", ok.replace("check = \"c\"", "check = \"d\"")),
                "unknown check",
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
                    ok.replace("run = \"true\"", "run = \"true\"\nexpect = \"\"")
                ),
                "empty expect",
            ),
        ] {
            assert!(ContractFile::parse(&bad).is_err(), "{why} was accepted");
        }
    }
}
