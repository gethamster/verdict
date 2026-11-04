//! `oss-verdict init`: a starter contract whose one check runs the project's
//! own tests. For a project it does not recognize, the check fails until it is
//! edited, so a fresh contract never passes without testing anything.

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
                "echo 'Edit .oss-verdict/contract.toml: make this check run your tests.' >&2; exit 1",
                None,
            ),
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
    format!(
        r#"# What "done" means for this project. Freeze it before the work with
# `oss-verdict freeze`; to change it later, bump `version` and freeze again.
project = "{project}"
thread = "main"
version = 1

[[check]]
id = "tests"
run = "{run}"
{expect}
[[obligation]]
id = "tests-pass"
claim = "The test suite passes."
falsifier = "any test fails"
check = "tests"
"#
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
    let shown = shown(&path);
    Ok(match kind {
        Kind::Other => format!(
            "wrote {shown}. Set its check to your test command (it fails until you do), \
             then run `oss-verdict freeze` before the work."
        ),
        _ => format!(
            "wrote {shown} for {}: its check runs `{}`. Review it, then run \
             `oss-verdict freeze` before the work.",
            kind.describe(),
            kind.check().0
        ),
    })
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
            "sha256:693aa468a312d3d909e8bc154f2567c662a56d0237cf3174f3de46d2ef5819b8",
        ),
        (
            Kind::Go,
            "sha256:fe6853e6d0fc5a40f7e0012d74a6b7defda52bc4644443a92dd1c5f1b11c4d67",
        ),
        (
            Kind::Python,
            "sha256:176480c7ba42fff940dcca22c5bd992537750ee0c92db35b9b28b64d12b78add",
        ),
        (
            Kind::Node,
            "sha256:5dc10a8150640fd5992e08e1b507e83a02f8ba2fd4b53c755fc2a227e752b102",
        ),
        (
            Kind::Other,
            "sha256:9a0e57244e2d5e42e51a5387936bb40283b846cf069612bf026d20c0197b21d7",
        ),
    ];
}
