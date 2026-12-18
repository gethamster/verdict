//! `oss-verdict init`: a starter contract whose check runs the project's own
//! tests. Where the test runner passes with no tests at all (Rust, Go), a
//! second check requires at least one; for a project it does not recognize,
//! the check fails until it is edited. Either way a fresh contract never
//! passes without testing anything.

use crate::contract::FILE;
use crate::{Error, Result};
use std::io::{ErrorKind, Write};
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

/// Recognize the generated command without interpreting user shell code.
pub fn has_placeholder(contract: &crate::contract::ContractFile) -> bool {
    contract
        .checks
        .iter()
        .any(|c| c.run == Kind::Other.check().0)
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
    let existing = crate::contract::standing(dir)?;
    if existing != FILE {
        return Err(Error::Usage(
            "A project contract folder already exists. Inspect it before you make changes.".into(),
        ));
    }
    let path = dir.join(FILE);
    let mut kind = Kind::detect(dir);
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
        let script = |name: &str| package.get("scripts")?.get(name)?.as_str();
        // An empty npm script can exit 0 without running a single test.
        match script("test") {
            Some(test) if test.trim().is_empty() => kind = Kind::Other,
            Some(_) => command = format!("{pm} run test"),
            None if pm == "bun" => command = "bun test".into(),
            None => command = format!("{pm} test"),
        }
        if script("typecheck").is_some_and(|s| !s.trim().is_empty()) {
            typecheck = Some(format!("{pm} run typecheck"));
        }
        manager = Some(pm);
    }
    let mut text = template(kind, &project_name(dir));
    if kind == Kind::Node {
        text = text.replace("npm test", &command);
        if let Some(check) = &typecheck {
            text.push_str(&format!("\n[[check]]\nid = \"typecheck\"\nrun = \"{check}\"\n\n[[obligation]]\nid = \"typecheck-passes\"\nclaim = \"The typecheck passes.\"\nfalsifier = \"the typecheck fails\"\ncheck = \"typecheck\"\n"));
        }
    }

    // Exclusive creation also refuses dangling links and concurrent writers.
    let io = |e: std::io::Error| Error::Local(format!("{}: {e}", path.display()));
    let folder = path.parent().expect("FILE has a parent");
    std::fs::create_dir_all(folder).map_err(io)?;
    let mut file = std::fs::File::create_new(&path).map_err(|e| {
        if e.kind() == ErrorKind::AlreadyExists {
            Error::Usage(format!(
                "{} already exists. To change a frozen contract, increase its version number.",
                path.display()
            ))
        } else {
            io(e)
        }
    })?;
    file.write_all(text.as_bytes()).map_err(io)?;
    let ignore = folder.join(".gitignore");
    let result = match std::fs::File::create_new(&ignore) {
        Ok(mut file) => {
            file.write_all(b"# Local stores, if configured inside this directory\n/*.db\n/*.db-*\n")
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    };
    result.map_err(|e| Error::Local(format!("{}: {e}", ignore.display())))?;
    let shown = shown(&path);
    let message = match kind {
        Kind::Other => format!("Set the test command in {shown}. The check fails until you do."),
        _ => format!(
            "New file {shown} for {}. The check runs `{command}`.{}",
            manager.map_or_else(
                || kind.describe().to_owned(),
                |pm| format!("a Node.js project that uses {pm}")
            ),
            if kind.has_tests().is_some() {
                " The contract requires at least one test."
            } else {
                ""
            }
        ),
    };
    Ok(format!(
        "{message}\nExamine the contract. Then use {} freeze.",
        crate::command::name()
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
