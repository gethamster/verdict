//! The digest of the artifact under evaluation: the project's files.
//!
//! In a git work tree it is the tree git would commit for the working tree,
//! untracked files included and ignored files excluded, computed through a
//! temporary index so the real staging area is never touched. Outside git it
//! is a manifest of every file's path, mode and SHA-256. Either is wrapped as
//! `sha256:` over canonical JSON, so anyone can recompute it.

use crate::{Error, Result};
use oss_verdict_schema::jcs;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

const DOMAIN: &str = "oss-verdict.artifact";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The git tree when `dir` is in a work tree, otherwise a manifest.
    Auto,
    /// Always a manifest of the files under `dir`.
    Manifest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub digest: String,
    /// `git_tree` or `manifest`.
    pub kind: &'static str,
    /// The git tree object id, lowercase hex, for a `git_tree` artifact.
    pub git_tree: Option<String>,
}

pub fn digest(dir: &Path, source: Source) -> Result<Artifact> {
    if source == Source::Auto {
        if let Some(top) = git_toplevel(dir) {
            let (format, tree) = git_tree(&top)?;
            return Ok(Artifact {
                digest: wrap(&json!({
                    "digest_version": 1, "kind": "git-tree",
                    "object_format": format, "tree": tree,
                })),
                kind: "git_tree",
                git_tree: Some(tree),
            });
        }
    }
    let mut entries = Vec::new();
    walk(dir, dir, &mut entries)?;
    entries.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Ok(Artifact {
        digest: wrap(&json!({"digest_version": 1, "kind": "manifest", "files": entries})),
        kind: "manifest",
        git_tree: None,
    })
}

fn wrap(v: &Value) -> String {
    let canon = jcs::canonicalize(v).expect("digest bodies hold strings and integers");
    let mut h = Sha256::new();
    h.update(DOMAIN.as_bytes());
    h.update([0]);
    h.update(canon.as_bytes());
    format!("sha256:{}", hex::encode(h.finalize()))
}

fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    // Line-ending conversion depends on machine settings; turn it off so two
    // machines hash the same tree.
    c.current_dir(dir)
        .args(["-c", "core.autocrlf=false", "-c", "core.safecrlf=false"]);
    c
}

fn output(mut c: Command, what: &str) -> Result<String> {
    let out = c
        .output()
        .map_err(|e| Error::Usage(format!("{what}: {e}")))?;
    if !out.status.success() {
        return Err(Error::Usage(format!(
            "{what}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn git_toplevel(dir: &Path) -> Option<PathBuf> {
    let mut c = git(dir);
    c.args(["rev-parse", "--show-toplevel"]);
    output(c, "git").ok().map(PathBuf::from)
}

fn git_tree(top: &Path) -> Result<(String, String)> {
    let mut c = git(top);
    c.args(["rev-parse", "--git-path", "index"]);
    let index = top.join(output(c, "git rev-parse")?);
    let tmp = std::env::temp_dir().join(format!(
        "oss-verdict-index-{}-{}",
        std::process::id(),
        nanos()
    ));
    // Start from the real index so unchanged files are not rehashed.
    if index.exists() {
        std::fs::copy(&index, &tmp).map_err(|e| Error::Usage(format!("copy git index: {e}")))?;
    }
    let result = (|| {
        let mut add = git(top);
        add.env("GIT_INDEX_FILE", &tmp)
            .args(["add", "--all", "--", "."]);
        output(add, "git add (temporary index)")?;
        let mut write = git(top);
        write.env("GIT_INDEX_FILE", &tmp).arg("write-tree");
        let tree = output(write, "git write-tree")?;
        let mut fmt = git(top);
        fmt.args(["rev-parse", "--show-object-format"]);
        let format = output(fmt, "git").unwrap_or_else(|_| "sha1".into());
        Ok((format, tree))
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<Value>) -> Result<()> {
    let read =
        std::fs::read_dir(dir).map_err(|e| Error::Usage(format!("read {}: {e}", dir.display())))?;
    for entry in read {
        let entry = entry.map_err(|e| Error::Usage(e.to_string()))?;
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .expect("walk stays under root")
            .to_string_lossy()
            .replace('\\', "/");
        if rel == ".git" {
            continue;
        }
        let meta = std::fs::symlink_metadata(&path).map_err(|e| Error::Usage(e.to_string()))?;
        let ft = meta.file_type();
        if ft.is_dir() {
            walk(root, &path, out)?;
            continue;
        }
        let (mode, bytes) = if ft.is_symlink() {
            let target = std::fs::read_link(&path).map_err(|e| Error::Usage(e.to_string()))?;
            ("120000", target.to_string_lossy().into_owned().into_bytes())
        } else {
            let bytes = std::fs::read(&path).map_err(|e| Error::Usage(e.to_string()))?;
            (
                if executable(&meta) {
                    "100755"
                } else {
                    "100644"
                },
                bytes,
            )
        };
        out.push(json!({"path": rel, "mode": mode, "sha256": hex::encode(Sha256::digest(&bytes))}));
    }
    Ok(())
}

#[cfg(unix)]
fn executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &std::fs::Metadata) -> bool {
    false
}

pub(crate) fn nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}
