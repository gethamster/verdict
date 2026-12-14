//! `oss-verdict init`: a starter contract whose check runs the project's own
//! tests. Where the test runner passes with no tests at all (Rust, Go), a
//! second check requires at least one; for a project it does not recognize,
//! the check fails until it is edited. Either way a fresh contract never
//! passes without testing anything.

use crate::contract::FILE;
use crate::{Error, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Rust,
    Go,
    Python,
    Node,
    Other,
}

impl Kind {
    /// The kind of project in `dir`, by its manifest. The first match wins,
    /// in this order: Cargo.toml, go.mod, a Python project file, package.json.
    pub fn detect(dir: &Path) -> Self {
        let has = |f: &str| dir.join(f).is_file();
        if has("Cargo.toml") {
            Self::Rust
        } else if has("go.mod") {
            Self::Go
        } else if [
            "pyproject.toml",
            "setup.py",
            "setup.cfg",
            "pytest.ini",
            "tox.ini",
        ]
        .iter()
        .any(|f| has(f))
        {
            Self::Python
        } else if has("package.json") {
            Self::Node
        } else {
            Self::Other
        }
    }

    /// The check's command, and the text a pass must print, if any.
    fn check(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Rust => ("cargo test", Some("test result: ok")),
            Self::Go => ("go test ./...", None),
            Self::Python => ("pytest", None),
            Self::Node => ("npm test", None),
            Self::Other => (
                "echo 'Edit this contract: make this check run your tests.' >&2; exit 1",
                None,
            ),
        }
    }

    /// A check that fails unless the project has at least one test, for test
    /// runners that pass when there are none. It lists the tests without
    /// running them; a build failure lists nothing, so it fails too.
    fn has_tests(self) -> Option<&'static str> {
        match self {
            Self::Rust => Some("cargo test -q -- --list | grep -q ': test$'"),
            Self::Go => Some("go test -list . ./... | grep -qE '^(Test|Example|Fuzz)'"),
            Self::Python | Self::Node | Self::Other => None,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Rust => "a Rust project",
            Self::Go => "a Go project",
            Self::Python => "a Python project",
            Self::Node => "a Node project",
            Self::Other => "a project of unknown kind",
        }
    }
}

/// The starter contract for `kind`, named `project`.
pub fn template(kind: Kind, project: &str) -> String {
    let (run, expect) = kind.check();
    let expect = match expect {
        Some(e) => format!("expect = \"{e}\"   # must appear in the output for a pass\n"),
        None => String::new(),
    };
    // `cargo test` and `go test` pass when there are no tests; this does not.
    let has_tests = match kind.has_tests() {
        Some(list) => format!(
            r#"
[[check]]
id = "has-tests"
run = "{list}"
"#
        ),
        None => String::new(),
    };
    let has_a_test = match kind.has_tests() {
        Some(_) => {
            r#"
[[obligation]]
id = "has-a-test"
claim = "The project has at least one test."
falsifier = "the test runner finds no test"
check = "has-tests"
"#
        }
        None => "",
    };
    format!(
        r#"# What "done" means for this project. Freeze it before the work with
# `oss-verdict freeze`; to change it later, bump `version` and freeze again.
project = "{project}"
thread = "main"
version = 1
# The checks share no files, ports or other state, so `run` may run them at
# once. If yours do, remove this line: they then run one at a time.
parallel = true

[[check]]
id = "tests"
run = "{run}"
{expect}{has_tests}
[[obligation]]
id = "tests-pass"
claim = "The test suite passes."
falsifier = "any test fails"
check = "tests"
{has_a_test}"#
    )
}

/// Write the starter contract into `dir`, never over an existing one. Returns
/// what to tell the user.
pub fn write(dir: &Path) -> Result<String> {
    let path = dir.join(FILE);
    if path.exists() {
        return Err(Error::Usage(format!(
            "{} already exists; edit it, or bump its `version` to change a frozen contract",
            path.display()
        )));
    }
    let kind = Kind::detect(dir);
    let io = |e: std::io::Error| Error::Local(format!("{}: {e}", path.display()));
    std::fs::create_dir_all(path.parent().expect("FILE has a parent")).map_err(io)?;
    std::fs::write(&path, template(kind, &project_name(dir))).map_err(io)?;
    let mut command = kind.check().0.to_owned();
    let mut manager = None;
    let mut typecheck = None;
    if kind == Kind::Node {
        let pm = [
            ("bun.lockb", "bun"),
            ("bun.lock", "bun"),
            ("pnpm-lock.yaml", "pnpm"),
            ("yarn.lock", "yarn"),
            ("package-lock.json", "npm"),
        ]
        .into_iter()
        .find(|(lock, _)| dir.join(lock).is_file())
        .map_or("npm", |(_, pm)| pm);
        let package: serde_json::Value = std::fs::read_to_string(dir.join("package.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let scripts = package.get("scripts");
        command = if scripts
            .and_then(|s| s.get("test"))
            .and_then(|s| s.as_str())
            .is_some()
        {
            format!("{pm} run test")
        } else if pm == "bun" {
            "bun test".into()
        } else {
            format!("{pm} test")
        };
        if scripts
            .and_then(|s| s.get("typecheck"))
            .and_then(|s| s.as_str())
            .is_some()
        {
            typecheck = Some(format!("{pm} run typecheck"));
        }
        manager = Some(pm);
        let mut text = template(kind, &project_name(dir)).replace("npm test", &command);
        if let Some(check) = &typecheck {
            text.push_str(&format!("\n[[check]]\nid = \"typecheck\"\nrun = \"{check}\"\n\n[[obligation]]\nid = \"typecheck-passes\"\nclaim = \"The typecheck passes.\"\nfalsifier = \"the typecheck fails\"\ncheck = \"typecheck\"\n"));
        }
        std::fs::write(&path, text).map_err(io)?;
    }
    let ignore = path.parent().unwrap().join(".gitignore");
    if !ignore.exists() {
        std::fs::write(
            &ignore,
            "# Local stores, if configured inside this directory\n/*.db\n/*.db-*\n",
        )
        .map_err(io)?;
    }
    let shown = shown(&path);
    let message = match kind {
        Kind::Other => format!(
            "wrote {shown}. Set its check to your test command (it fails until you do), \
             then run `oss-verdict freeze` before the work."
        ),
        _ => format!(
            "wrote {shown} for {}: its check runs `{}`{}. Review it, then run \
             `oss-verdict freeze` before the work.",
            manager.map_or_else(
                || kind.describe().to_owned(),
                |pm| format!("a {pm} project")
            ),
            command,
            if kind.has_tests().is_some() {
                ", and a second check requires at least one test"
            } else {
                ""
            }
        ),
    };
    Ok(format!(
        "{message} Commit the contract file and .gitignore. Frozen state is kept in your user data directory; do not commit a local store."
    ))
}

/// The project's folder name, if it is usable as a contract key.
fn project_name(dir: &Path) -> String {
    let name = std::fs::canonicalize(dir)
        .ok()
        .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()));
    match name {
        Some(n)
            if !n.is_empty()
                && n != "."
                && n != ".."
                && !n.contains(['/', '"', '\\'])
                && !n.chars().any(char::is_control) =>
        {
            n
        }
        _ => "my-project".into(),
    }
}

fn shown(path: &Path) -> String {
    path.strip_prefix(".")
        .map(PathBuf::from)
        .unwrap_or_else(|_| path.to_owned())
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ContractFile, Project};

    fn digest(kind: Kind) -> String {
        Project {
            dir: PathBuf::from("."),
            tenant: "local".into(),
            contract: ContractFile::parse(&template(kind, "my-project")).unwrap(),
            file: FILE.into(),
            source: None,
        }
        .digest()
        .unwrap()
    }

    #[test]
    fn templates_parse_and_freeze_to_pinned_digests() {
        // If one of these changes, a template or a default changed, and
        // contracts written from it would stop matching their frozen selves.
        for (kind, pinned) in PINNED {
            assert_eq!(digest(kind), pinned, "{kind:?}");
        }
    }

    const PINNED: [(Kind, &str); 5] = [
        (
            Kind::Rust,
            "sha256:f4f1866a0390f15d75640603b1ecf395dee15ac03cb6591b03894a77e6684081",
        ),
        (
            Kind::Go,
            "sha256:ceff4c3e5c31ce57df681a1c203e7204ee6ee40c33ad7d6e922846bcf678edfb",
        ),
        (
            Kind::Python,
            "sha256:f0054be4401ae0e902fb459ff0cb2c55d5407f699d57ac5690e16d8b465fb632",
        ),
        (
            Kind::Node,
            "sha256:df29bb810fde0f5636d45655c46d065a338daf2271c6ba516c004d5932c5ba0e",
        ),
        (
            Kind::Other,
            "sha256:f6fb999f4215f45c84036da52b6eca82d157c783cf804fd1546391c28d87bbdc",
        ),
    ];
}
