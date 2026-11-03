//! The contract file, `.oss-verdict/contract.toml`: checks (commands that
//! produce evidence) and the obligations they prove.

use crate::{Error, Result};
use oss_verdict_schema::obligation::{
    EvidenceRequirement, Obligation, ObligationKind, ObligationOrigin,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const FILE: &str = ".oss-verdict/contract.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractFile {
    #[serde(default = "default_tenant")]
    pub tenant: String,
    pub project: String,
    pub thread: String,
    /// Bump this to freeze changed obligations or checks.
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
/// directory.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub run: String,
    /// Text that must appear in the output for a pass, so a command that
    /// exits 0 without doing the work (for example running zero tests) fails.
    #[serde(default)]
    pub expect: Option<String>,
    #[serde(default = "default_timeout")]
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
    #[serde(default)]
    pub min_confidence: Option<f64>,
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
    600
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
        let contract: ContractFile =
            toml::from_str(&text).map_err(|e| Error::Usage(format!("{}: {e}", path.display())))?;
        contract.validate()?;
        Ok(Self {
            dir: dir.to_owned(),
            contract,
        })
    }
}

impl ContractFile {
    fn validate(&self) -> Result<()> {
        let bad = |m: String| Err(Error::Usage(format!("{FILE}: {m}")));
        let mut ids = HashSet::new();
        for c in &self.checks {
            if !ids.insert(c.id.as_str()) {
                return bad(format!("check `{}` is defined twice", c.id));
            }
            if c.timeout_secs == 0 {
                return bad(format!("check `{}` needs a timeout above 0", c.id));
            }
        }
        let mut obls = HashSet::new();
        for o in &self.obligations {
            if !obls.insert(o.id.as_str()) {
                return bad(format!("obligation `{}` is defined twice", o.id));
            }
            if !ids.contains(o.check.as_str()) {
                return bad(format!(
                    "obligation `{}` uses check `{}`, which is not defined",
                    o.id, o.check
                ));
            }
            if o.min_confidence.is_some_and(|c| !(0.0..=1.0).contains(&c)) {
                return bad(format!(
                    "obligation `{}`: min_confidence must be 0 to 1",
                    o.id
                ));
            }
        }
        if !self.obligations.iter().any(|o| o.mandatory) {
            return bad("at least one obligation must be mandatory".into());
        }
        Ok(())
    }

    pub fn check(&self, id: &str) -> &Check {
        self.checks
            .iter()
            .find(|c| c.id == id)
            .expect("validated: every obligation's check exists")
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
                    min_confidence: o.min_confidence,
                },
                acceptance_rule: o.acceptance_rule.clone(),
                falsifier: o.falsifier.clone(),
                limitations: o.limitations.clone(),
                origin: o.origin,
            })
            .collect()
    }

    /// The checks as they are frozen with the contract. Unset and default
    /// fields are left out, so the frozen form stays minimal.
    pub fn checks_json(&self) -> Value {
        self.checks
            .iter()
            .map(|c| {
                let mut v = json!({"id": c.id, "run": c.run});
                if let Some(e) = &c.expect {
                    v["expect"] = e.as_str().into();
                }
                if c.timeout_secs != default_timeout() {
                    v["timeout_secs"] = c.timeout_secs.into();
                }
                v
            })
            .collect()
    }

    /// The body of `POST /v1/contracts`.
    pub fn freeze_body(&self) -> Value {
        json!({
            "tenant": self.tenant, "project": self.project, "thread": self.thread,
            "version": self.version, "checks": self.checks_json(),
            "obligations": self.obligations(), "decision_refs": self.decision_refs,
            "content_hashes": {}, "author_model": self.author,
        })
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

    pub fn label(&self) -> String {
        format!(
            "{}/{}/{} v{}",
            self.tenant, self.project, self.thread, self.version
        )
    }
}

/// The file `oss-verdict init` writes.
pub const TEMPLATE: &str = r#"# oss-verdict contract. Obligations are frozen the first time they are run;
# to change them afterwards, bump `version`.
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
