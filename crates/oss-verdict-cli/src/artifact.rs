//! The digest of the artifact under evaluation: the project's files.
//!
//! **In a git work tree** (the directory or an ancestor has a `.git` entry)
//! the artifact is the whole work tree, as the tree git would write if every
//! change the checks can see were staged: tracked files, including ones that
//! now match `.gitignore`, plus untracked files that are not ignored. It is
//! computed in a copy of the index, so the real staging area is never
//! touched. Files hidden from git by `assume-unchanged` or `skip-worktree`
//! are looked at like any other, so an edit to them still changes the digest.
//! Submodules count at their checked-out commit. In a work tree, git has to
//! work: any git failure is an error, never a silent switch to a manifest.
//!
//! **Elsewhere** it is a manifest of every file under the directory: path,
//! git-style mode and SHA-256 of the content (a symlink's target). Entries
//! named `.git` are skipped. There are no ignore rules, so anyone can
//! recompute a manifest from the files alone.
//!
//! Either way the digest is `sha256:` of `oss-verdict.artifact`, a zero byte
//! and the canonical JSON (RFC 8785) of a body that names the kind. See
//! `docs/verdict-predicate-v1.md` for the exact bodies and how to recompute them.

use crate::{Error, Result};
use oss_verdict_schema::jcs;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const DOMAIN: &str = "oss-verdict.artifact";

/// The `-c` settings every git call uses, so two machines hash the same tree
/// and no cache can hide a change.
pub const GIT_SETTINGS: [&str; 4] = [
    "core.autocrlf=false",
    "core.safecrlf=false",
    "core.fsmonitor=false",
    "core.untrackedCache=false",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The git tree in a work tree, otherwise a manifest.
    Auto,
    /// Always a manifest of the files under the directory.
    Manifest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    /// `sha256:<hex>`.
    pub digest: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    GitTree {
        /// `sha1` or `sha256`.
        object_format: String,
        /// The tree object id, lowercase hex.
        tree: String,
        top: PathBuf,
    },
    Manifest {
        files: Vec<Entry>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub path: String,
    pub mode: &'static str,
    pub sha256: String,
}

impl Artifact {
    /// `git_tree` or `manifest`.
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            Kind::GitTree { .. } => "git_tree",
            Kind::Manifest { .. } => "manifest",
        }
    }
}

pub fn digest(dir: &Path, source: Source) -> Result<Artifact> {
    if source == Source::Auto && in_work_tree(dir) {
        let top = PathBuf::from(git_out(dir, &["rev-parse", "--show-toplevel"], None)?);
        let (object_format, tree) = git_tree(&top)?;
        let body = json!({
            "digest_version": 1, "kind": "git_tree",
            "object_format": object_format, "tree": tree,
        });
        return Ok(Artifact {
            digest: wrap(&body),
            kind: Kind::GitTree {
                object_format,
                tree,
                top,
            },
        });
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let body = json!({"digest_version": 1, "kind": "manifest", "files": files});
    Ok(Artifact {
        digest: wrap(&body),
        kind: Kind::Manifest { files },
    })
}

/// The paths that differ between two digests of the same directory.
pub fn changed(before: &Artifact, after: &Artifact) -> Vec<String> {
    match (&before.kind, &after.kind) {
        (Kind::GitTree { tree: a, top, .. }, Kind::GitTree { tree: b, .. }) => git_out(
            top,
            &["diff-tree", "-r", "--name-only", "--no-renames", a, b],
            None,
        )
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_else(|e| vec![format!("(could not list them: {e})")]),
        (Kind::Manifest { files: a }, Kind::Manifest { files: b }) => {
            let index = |fs: &[Entry]| -> BTreeMap<String, (String, String)> {
                fs.iter()
                    .map(|e| (e.path.clone(), (e.mode.to_owned(), e.sha256.clone())))
                    .collect()
            };
            let (a, b) = (index(a), index(b));
            let paths: std::collections::BTreeSet<&String> = a
                .keys()
                .chain(b.keys())
                .filter(|p| a.get(*p) != b.get(*p))
                .collect();
            paths.into_iter().cloned().collect()
        }
        _ => vec!["(the artifact kind changed)".into()],
    }
}

fn wrap(body: &Value) -> String {
    let canon = jcs::canonicalize(body).expect("digest bodies hold only strings and integers");
    let mut h = Sha256::new();
    h.update(DOMAIN.as_bytes());
    h.update([0]);
    h.update(canon.as_bytes());
    format!("sha256:{}", hex::encode(h.finalize()))
}

/// A git work tree: `GIT_DIR` is set, or `dir` or an ancestor has `.git`.
fn in_work_tree(dir: &Path) -> bool {
    std::env::var_os("GIT_DIR").is_some()
        || dir
            .canonicalize()
            .unwrap_or_else(|_| dir.to_owned())
            .ancestors()
            .any(|d| d.join(".git").symlink_metadata().is_ok())
}

/// Run git in `dir` with [`GIT_SETTINGS`], optionally on another index file.
fn git(dir: &Path, args: &[&str], index: Option<&Path>) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir).env("LC_ALL", "C");
    for s in GIT_SETTINGS {
        c.args(["-c", s]);
    }
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    c.args(args);
    c
}

fn git_out(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<String> {
    finish(git(dir, args, index).output(), args)
}

fn finish(out: std::io::Result<std::process::Output>, args: &[&str]) -> Result<String> {
    let what = format!("git {}", args.first().copied().unwrap_or(""));
    let out = out.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Error::Local(
            "this is a git work tree, but git is not installed; install git, or pass a \
             directory outside the work tree"
                .into(),
        ),
        _ => Error::Local(format!("{what}: {e}")),
    })?;
    if !out.status.success() {
        return Err(Error::Local(format!(
            "{what} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    String::from_utf8(out.stdout)
        .map(|s| s.trim().to_owned())
        .map_err(|_| Error::Local(format!("{what} printed something that is not UTF-8")))
}

fn git_tree(top: &Path) -> Result<(String, String)> {
    let real = PathBuf::from(git_out(
        top,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        None,
    )?);
    let tmp = TempIndex::new();
    // Start from the real index, so unchanged files are not hashed again.
    if real.exists() {
        std::fs::copy(&real, &tmp.0)
            .map_err(|e| Error::Local(format!("copying the git index: {e}")))?;
    }
    let idx = Some(tmp.0.as_path());
    // Look at every file, including ones flagged assume-unchanged or
    // skip-worktree in the copy.
    let mut list = git(top, &["ls-files", "-z"], idx);
    let paths = list
        .output()
        .map_err(|e| Error::Local(format!("git ls-files: {e}")))?;
    if !paths.status.success() {
        return Err(Error::Local(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&paths.stderr).trim()
        )));
    }
    // One flag per call: given both, git applies only the first.
    for flag in ["--no-assume-unchanged", "--no-skip-worktree"] {
        let args = ["update-index", flag, "-z", "--stdin"];
        let mut clear = git(top, &args, idx)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Error::Local(format!("git update-index: {e}")))?;
        if let Some(mut stdin) = clear.stdin.take() {
            stdin
                .write_all(&paths.stdout)
                .map_err(|e| Error::Local(format!("git update-index: {e}")))?;
        }
        finish(clear.wait_with_output(), &args)?;
    }
    git_out(top, &["add", "--all"], idx)?;
    let tree = git_out(top, &["write-tree"], idx)?;
    let format = git_out(top, &["rev-parse", "--show-object-format"], None)?;
    Ok((format, tree))
}

/// A temporary index file, removed when dropped.
struct TempIndex(PathBuf);

impl TempIndex {
    /// Unique per process and call: clocks are too coarse to tell two
    /// concurrent digests apart.
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!("oss-verdict-index-{}-{n}", std::process::id())))
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<Entry>) -> Result<()> {
    let io = |p: &Path, e: std::io::Error| Error::Local(format!("{}: {e}", p.display()));
    for entry in std::fs::read_dir(dir).map_err(|e| io(dir, e))? {
        let entry = entry.map_err(|e| io(dir, e))?;
        if entry.file_name() == ".git" {
            continue;
        }
        let path = entry.path();
        let rel = path.strip_prefix(root).map_err(|_| {
            Error::Local(format!("{} is outside {}", path.display(), root.display()))
        })?;
        let rel = rel
            .to_str()
            .ok_or_else(|| {
                Error::Local(format!(
                    "{}: file names must be UTF-8 to be part of a manifest",
                    path.display()
                ))
            })?
            .replace('\\', "/");
        let meta = std::fs::symlink_metadata(&path).map_err(|e| io(&path, e))?;
        let ft = meta.file_type();
        let (mode, bytes) = if ft.is_dir() {
            walk(root, &path, out)?;
            continue;
        } else if ft.is_symlink() {
            let target = std::fs::read_link(&path).map_err(|e| io(&path, e))?;
            let target = target.to_str().ok_or_else(|| {
                Error::Local(format!("{}: symlink targets must be UTF-8", path.display()))
            })?;
            ("120000", target.as_bytes().to_vec())
        } else if ft.is_file() {
            let bytes = std::fs::read(&path).map_err(|e| io(&path, e))?;
            (
                if executable(&meta) {
                    "100755"
                } else {
                    "100644"
                },
                bytes,
            )
        } else {
            return Err(Error::Local(format!(
                "{}: only files, directories and symlinks can be part of a manifest",
                path.display()
            )));
        };
        out.push(Entry {
            path: rel,
            mode,
            sha256: hex::encode(Sha256::digest(&bytes)),
        });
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
