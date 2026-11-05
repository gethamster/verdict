//! The digest of the artifact under evaluation: the project's files.
//!
//! **In a git work tree** (the directory or an ancestor has a `.git` entry)
//! the artifact is the whole work tree, as the tree git would write if every
//! change to files git does not ignore were staged: tracked files, including
//! ones that now match `.gitignore`, plus untracked files that are not
//! ignored. Files flagged `assume-unchanged` or `skip-worktree` are looked at
//! like any other. It is computed in a copy of the index inside a private
//! temporary directory, so the real index is never touched (git does store
//! the new blobs and trees as loose objects, as `git add` would).
//!
//! What the checks can see but the tree cannot hold is never silently left
//! out:
//! - a project directory that is not in the tree (for example ignored by the
//!   repository) is an error;
//! - a nested repository or submodule with uncommitted changes is an error
//!   (one without them counts at its checked-out commit);
//! - ignored files present before the checks run are reported in
//!   [`Artifact::ignored`], and become limitations of the verdict.
//!
//! In a work tree git has to work: any git failure is an error, never a
//! silent switch to a manifest.
//!
//! **Elsewhere** it is a manifest of every file under the directory: path,
//! git-style mode and SHA-256 of the content (a symlink's target). Entries
//! named `.git` are skipped. There are no ignore rules, so anyone can
//! recompute a manifest from the files alone.
//!
//! Either way the digest is `sha256:` of `oss-verdict.artifact`, a zero byte
//! and the canonical JSON (RFC 8785) of a body that names the kind. See
//! `docs/verdict-predicate-v1.md` for the exact bodies and how to recompute them.

use crate::tools::Tools;
use crate::{Error, Result};
use oss_verdict_schema::jcs;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Hashed into every artifact digest: never change it (rename:keep).
const DOMAIN: &str = "oss-verdict.artifact"; // rename:keep

/// The `-c` settings every git call uses, so no cache can hide a change and
/// a line-ending check never stops the hashing. Line endings themselves
/// follow the repository's own settings (`core.autocrlf`, `.gitattributes`),
/// so the tree is the one git would commit: a clean checkout hashes to its
/// commit's tree on every machine, CRLF Windows checkouts included.
pub const GIT_SETTINGS: [&str; 3] = [
    "core.safecrlf=false",
    "core.fsmonitor=false",
    "core.untrackedCache=false",
];

/// How many ignored paths a report names before summarizing the rest.
const IGNORED_SHOWN: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The git tree in a work tree, otherwise a manifest.
    Auto,
    /// Always a manifest of the files under the directory.
    Manifest,
}

/// The files under evaluation. Built only in this module, so the digest and
/// what it was computed from always agree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    digest: String,
    kind: Kind,
    ignored: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    GitTree {
        /// `sha1` or `sha256`.
        object_format: String,
        /// The tree object id, lowercase hex.
        tree: String,
        /// A directory git runs in for this tree (the work tree, or the
        /// repository for a commit); not part of the identity.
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
    /// `sha256:<hex>`.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn kind(&self) -> &Kind {
        &self.kind
    }

    /// `git_tree` or `manifest`.
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            Kind::GitTree { .. } => "git_tree",
            Kind::Manifest { .. } => "manifest",
        }
    }

    /// Ignored paths in the work tree (directories collapsed), which the
    /// checks can see but the digest does not cover.
    pub fn ignored(&self) -> &[String] {
        &self.ignored
    }

    /// The verdict limitation for what the digest does not cover, if any.
    pub fn limitation(&self) -> Option<String> {
        if self.ignored.is_empty() {
            return None;
        }
        let shown: Vec<&str> = self
            .ignored
            .iter()
            .take(IGNORED_SHOWN)
            .map(String::as_str)
            .collect();
        let more = self.ignored.len() - shown.len();
        Some(format!(
            "judged in a work tree with ignored files present, which the checks could read \
             but the artifact digest does not cover: {}{}",
            shown.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        ))
    }
}

pub fn digest(dir: &Path, source: Source) -> Result<Artifact> {
    if source == Source::Auto && in_work_tree(dir) {
        return git_artifact(dir);
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let body = json!({"digest_version": 1, "kind": "manifest", "files": files});
    Ok(Artifact {
        digest: wrap(&body),
        kind: Kind::Manifest { files },
        ignored: Vec::new(),
    })
}

/// The paths that differ between two digests of the same directory.
pub fn changed(before: &Artifact, after: &Artifact) -> Vec<Change> {
    let unknown = |what: String| {
        vec![Change {
            path: what,
            how: How::Changed,
        }]
    };
    match (&before.kind, &after.kind) {
        (Kind::GitTree { tree: a, top, .. }, Kind::GitTree { tree: b, .. }) => git_out(
            top,
            &["diff-tree", "-r", "--name-status", "--no-renames", a, b],
            None,
        )
        .map(|s| {
            s.lines()
                .filter_map(|l| l.split_once('\t'))
                .map(|(status, path)| Change {
                    path: path.to_owned(),
                    how: match status {
                        "A" => How::Created,
                        "D" => How::Deleted,
                        _ => How::Changed,
                    },
                })
                .collect()
        })
        .unwrap_or_else(|e| unknown(format!("(could not list them: {e})"))),
        (Kind::Manifest { files: a }, Kind::Manifest { files: b }) => {
            let index = |fs: &[Entry]| -> BTreeMap<String, (&'static str, String)> {
                fs.iter()
                    .map(|e| (e.path.clone(), (e.mode, e.sha256.clone())))
                    .collect()
            };
            let (a, b) = (index(a), index(b));
            let paths: BTreeSet<&String> = a
                .keys()
                .chain(b.keys())
                .filter(|p| a.get(*p) != b.get(*p))
                .collect();
            paths
                .into_iter()
                .map(|p| Change {
                    path: p.clone(),
                    how: match (a.contains_key(p), b.contains_key(p)) {
                        (false, _) => How::Created,
                        (_, false) => How::Deleted,
                        _ => How::Changed,
                    },
                })
                .collect()
        }
        _ => unknown("(the artifact kind changed)".into()),
    }
}

/// One file that differs between two digests of the same project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub how: How,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Created,
    Changed,
    Deleted,
}

impl std::fmt::Display for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let how = match self.how {
            How::Created => "created",
            How::Changed => "changed",
            How::Deleted => "deleted",
        };
        write!(f, "{} ({how})", self.path)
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

/// The tree of commit `rev` in the repository at `dir`, a work tree or a bare
/// repository. Git's own errors (no git, not a repository, an untrusted
/// owner) are reported as they are; only a name that is not a commit is
/// this error.
pub fn commit_tree(dir: &Path, rev: &str) -> Result<String> {
    git_out(dir, &["rev-parse", "--git-dir"], None)?;
    let spec = format!("{rev}^{{tree}}");
    git_out(
        dir,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ],
        None,
    )
    .map_err(|_| {
        Error::Usage(format!(
            "{rev} is not a commit in the git repository at {}",
            dir.display()
        ))
    })
}

/// The files of a commit's `tree` (from [`commit_tree`]), without checking
/// anything out: the digest a clean checkout of that commit gets.
pub fn at_tree(dir: &Path, tree: &str) -> Result<Artifact> {
    let object_format = git_out(dir, &["rev-parse", "--show-object-format"], None)?;
    Ok(git_tree_artifact(
        object_format,
        tree.to_owned(),
        dir.to_owned(),
        Vec::new(),
    ))
}

/// The text of `path` in a commit's `tree`. `path` is relative to `dir`
/// (the repository's top for a bare repository), and may not be absolute or
/// climb out with `..`. `rev` names the commit in errors.
pub fn file_in_tree(dir: &Path, tree: &str, rev: &str, path: &Path) -> Result<String> {
    use std::path::Component;
    if !path
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(Error::Usage(format!(
            "with --commit, the contract is a path inside the commit, relative to the \
             project directory: {} is not",
            path.display()
        )));
    }
    let prefix = git_out(dir, &["rev-parse", "--show-prefix"], None)?;
    let path = path
        .to_str()
        .ok_or_else(|| Error::Usage(format!("{} is not a UTF-8 path", path.display())))?;
    let full = format!("{prefix}{}", path.trim_start_matches("./"));
    if git_out(
        dir,
        &["ls-tree", "--full-tree", "--name-only", tree, "--", &full],
        None,
    )?
    .is_empty()
    {
        return Err(Error::Usage(format!("commit {rev} has no {full}")));
    }
    let bytes = run_git(dir, &["cat-file", "blob", &format!("{tree}:{full}")], None)?;
    if !bytes.status.success() {
        return Err(Error::Local(format!(
            "git cat-file failed: {}",
            String::from_utf8_lossy(&bytes.stderr).trim()
        )));
    }
    String::from_utf8(bytes.stdout)
        .map_err(|_| Error::Usage(format!("{full} in commit {rev} is not UTF-8")))
}

/// A git-tree artifact. Every git-tree digest is built here, so a work
/// tree's and a commit's agree whenever their trees do.
fn git_tree_artifact(
    object_format: String,
    tree: String,
    top: PathBuf,
    ignored: Vec<String>,
) -> Artifact {
    let body = json!({
        "digest_version": 1, "kind": "git_tree",
        "object_format": object_format, "tree": tree,
    });
    Artifact {
        digest: wrap(&body),
        kind: Kind::GitTree {
            object_format,
            tree,
            top,
        },
        ignored,
    }
}

/// The folder whose files make up the artifact: the top of the git work tree
/// holding `dir`, or `dir` itself.
pub fn root(dir: &Path) -> PathBuf {
    if in_work_tree(dir) {
        if let Ok(top) = git_out(dir, &["rev-parse", "--show-toplevel"], None) {
            return PathBuf::from(top);
        }
    }
    dir.to_owned()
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

/// git in `dir` with [`GIT_SETTINGS`], optionally on another index file. It
/// and the programs it runs (a filter driver, say) come from outside the
/// files at `dir` (see [`Tools`]).
fn git(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<Command> {
    git_in(&Tools::for_files(dir), dir, args, index)
}

/// [`git`], with programs from outside the files `tools` was made for.
fn git_in(tools: &Tools, dir: &Path, args: &[&str], index: Option<&Path>) -> Result<Command> {
    let exe = if cfg!(windows) { "git.exe" } else { "git" };
    let Some(exe) = tools.find(exe).next() else {
        return Err(Error::Local(
            "this is a git work tree, but git is not installed; install git, or pass a \
             directory outside the work tree"
                .into(),
        ));
    };
    let mut c = Command::new(exe);
    c.current_dir(dir)
        .env("LC_ALL", "C")
        .env("PATH", tools.path());
    for s in GIT_SETTINGS {
        c.args(["-c", s]);
    }
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    c.args(args);
    Ok(c)
}

/// Run [`git`] to the end.
fn run_git(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<Output> {
    git(dir, args, index)?
        .output()
        .map_err(|e| spawn_error(dir, args, e))
}

/// The filter drivers git knows of, with the config each comes from.
const FILTERS: [&str; 4] = [
    "config",
    "--show-scope",
    "--get-regexp",
    r"^filter\..*\.(clean|process)$",
];

/// Refuse a repository whose own config defines a filter driver: git runs
/// its program on the files as it hashes them, so they would hash as that
/// program says. Drivers from the user's global or the system config stay
/// allowed (and run with a PATH outside the files). `config` is git running
/// [`FILTERS`] in the repository at `dir`.
fn refuse_own_filters(mut config: Command, dir: &Path) -> Result<()> {
    let out = config.output().map_err(|e| spawn_error(dir, &FILTERS, e))?;
    if out.status.code() == Some(1) && out.stdout.is_empty() {
        return Ok(()); // none at all
    }
    for line in finish(out, &FILTERS)?.lines() {
        let Some((scope, entry)) = line.split_once('\t') else {
            continue;
        };
        if !matches!(scope, "system" | "global" | "command") {
            let key = entry.split(' ').next().unwrap_or(entry);
            return Err(Error::Usage(format!(
                "the git repository at {} sets {key} in its own config, a filter git would run \
                 on the files as it hashes them, so they could hash as anything. Move it to your \
                 global git config, or remove it.",
                dir.display()
            )));
        }
    }
    Ok(())
}

fn git_out(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<String> {
    finish(run_git(dir, args, index)?, args).map(|s| s.trim().to_owned())
}

/// Run git with `input` on stdin.
fn git_with_input(dir: &Path, args: &[&str], index: Option<&Path>, input: &[u8]) -> Result<String> {
    let mut child = git(dir, args, index)?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| spawn_error(dir, args, e))?;
    let failed = |e: std::io::Error| Error::Local(format!("git {}: {e}", args[0]));
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).map_err(failed)?;
    }
    finish(child.wait_with_output().map_err(failed)?, args)
}

/// git, found up front, could not start in `dir`: when the system says
/// something is missing, that is `dir`.
fn spawn_error(dir: &Path, args: &[&str], e: std::io::Error) -> Error {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match e.kind() {
        NotFound | NotADirectory => Error::Local(format!("{} does not exist", dir.display())),
        _ => Error::Local(format!("git {}: {e}", args.first().copied().unwrap_or(""))),
    }
}

/// The raw stdout of a finished git, or its failure as an error.
fn finish(out: Output, args: &[&str]) -> Result<String> {
    if !out.status.success() {
        return Err(Error::Local(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    String::from_utf8(out.stdout).map_err(|_| {
        Error::Local(format!(
            "git {} printed something that is not UTF-8",
            args.first().copied().unwrap_or("")
        ))
    })
}

fn git_artifact(dir: &Path) -> Result<Artifact> {
    let top = PathBuf::from(git_out(dir, &["rev-parse", "--show-toplevel"], None)?);
    // The project directory relative to the top, with a trailing slash.
    let prefix = git_out(dir, &["rev-parse", "--show-prefix"], None)?;
    let real = PathBuf::from(git_out(
        &top,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        None,
    )?);
    refuse_own_filters(git(&top, &FILTERS, None)?, &top)?;
    let tmp = crate::private_temp_dir("oss-verdict-index-")?;
    let index = tmp.path().join("index");
    // Start from the real index, so unchanged files are not hashed again.
    if real.exists() {
        std::fs::copy(&real, &index)
            .map_err(|e| Error::Local(format!("copying the git index: {e}")))?;
    }
    let idx = Some(index.as_path());
    // Look at every file, including ones flagged assume-unchanged or
    // skip-worktree in the copy. One flag per call: given both, git applies
    // only the first.
    let paths = finish(run_git(&top, &["ls-files", "-z"], idx)?, &["ls-files"])?;
    for flag in ["--no-assume-unchanged", "--no-skip-worktree"] {
        git_with_input(
            &top,
            &["update-index", flag, "-z", "--stdin"],
            idx,
            paths.as_bytes(),
        )?;
    }
    git_out(&top, &["add", "--all"], idx)?;
    let tree = git_out(&top, &["write-tree"], idx)?;
    let object_format = git_out(&top, &["rev-parse", "--show-object-format"], None)?;

    if !prefix.is_empty() {
        let entry = git_out(
            &top,
            &["ls-tree", "--name-only", &tree, "--", &prefix],
            None,
        )?;
        if entry.is_empty() {
            return Err(Error::Usage(format!(
                "{} is not part of the files git sees in {} (is it ignored?), so no digest \
                 would cover it. Judge it from outside that repository, or stop ignoring it.",
                dir.display(),
                top.display()
            )));
        }
    }
    refuse_dirty_nested(&top, idx)?;
    let ignored = finish(
        run_git(
            &top,
            &[
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
            ],
            idx,
        )?,
        &["ls-files"],
    )?
    .split('\0')
    .filter(|p| !p.is_empty())
    .map(str::to_owned)
    .collect();

    Ok(git_tree_artifact(object_format, tree, top, ignored))
}

/// A nested repository or submodule counts at its checked-out commit, so
/// uncommitted changes inside one would be invisible to the digest.
fn refuse_dirty_nested(top: &Path, idx: Option<&Path>) -> Result<()> {
    let tools = Tools::for_files(top);
    let staged = finish(run_git(top, &["ls-files", "-s", "-z"], idx)?, &["ls-files"])?;
    for entry in staged.split('\0').filter(|e| e.starts_with("160000 ")) {
        let Some((_, path)) = entry.split_once('\t') else {
            continue;
        };
        let nested = top.join(path);
        if nested.join(".git").symlink_metadata().is_err() {
            continue; // not checked out: there are no files to see
        }
        // Its own git, run like any other here: with programs from outside
        // the outer files and GIT_SETTINGS, so its config cannot hide a change.
        let nested_git = |args: &[&str]| -> Result<Command> {
            let mut c = git_in(&tools, &nested, args, None)?;
            c.env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE");
            Ok(c)
        };
        refuse_own_filters(nested_git(&FILTERS)?, &nested)?;
        let args = [
            "status",
            "--porcelain",
            "--ignore-submodules=none",
            "--untracked-files=all",
        ];
        let status = nested_git(&args)?
            .output()
            .map_err(|e| spawn_error(&nested, &args, e))?;
        let out = finish(status, &args)?;
        if !out.trim().is_empty() {
            return Err(Error::Usage(format!(
                "{path} is a nested repository with uncommitted changes, which the digest \
                 cannot see (it records only the nested commit). Commit them there, or \
                 remove them, then run again."
            )));
        }
    }
    Ok(())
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
