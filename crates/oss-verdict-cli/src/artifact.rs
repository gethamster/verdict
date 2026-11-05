//! The digest of the artifact under evaluation: the project's files.
//!
//! **In a git work tree** (the directory or an ancestor has a `.git` entry)
//! the artifact is the whole work tree, as the tree git would write if every
//! change to files git does not ignore were staged: tracked files, including
//! ones that now match `.gitignore`, plus untracked files that are not
//! ignored. Files flagged `assume-unchanged` or `skip-worktree` are looked at
//! like any other. It is computed in a private index that takes only the
//! list of tracked paths from the real one, so every file is hashed afresh
//! and the real index is never touched (git does store the new blobs and
//! trees as loose objects, as `git add` would). No git hook runs.
//!
//! What the checks can see but the tree cannot hold is never silently left
//! out:
//! - a project directory that is not in the tree (for example ignored by the
//!   repository) is an error;
//! - a nested repository or submodule, at any depth, whose files differ from
//!   its checked-out commit is an error (one that matches counts at it);
//! - ignored files present before the checks run, nested repositories'
//!   included, are reported in [`Artifact::ignored`], and become limitations
//!   of the verdict.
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
/// a line-ending check never stops the hashing. (The digest also hashes
/// every file afresh, so these are a second guard.) Line endings themselves
/// follow the repository's own settings (`core.autocrlf`, `.gitattributes`),
/// so the tree is the one git would commit: a clean checkout hashes to its
/// commit's tree on every machine, CRLF Windows checkouts included.
pub const GIT_SETTINGS: [&str; 5] = [
    "core.safecrlf=false",
    "core.fsmonitor=false",
    "core.untrackedCache=false",
    "core.checkStat=default",
    "core.trustctime=true",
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
    let mut c = git_in(&Tools::for_files(dir)?, dir, args)?;
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    Ok(c)
}

/// git in `dir`, with programs from outside the files `tools` was made for,
/// [`GIT_SETTINGS`], and no hooks: `core.hooksPath` names a path under this
/// program's own file, where no hook can exist, so a hook among the files
/// (one run each time git writes an index, say) never runs.
fn git_in(tools: &Tools, dir: &Path, args: &[&str]) -> Result<Command> {
    let exe = if cfg!(windows) { "git.exe" } else { "git" };
    let Some(exe) = tools.find(exe).next() else {
        return Err(Error::Local(
            "this is a git work tree, but git is not installed; install git, or pass a \
             directory outside the work tree"
                .into(),
        ));
    };
    let no_hooks = std::env::current_exe()
        .map_err(|e| Error::Local(format!("finding this program, to keep git hooks off: {e}")))?;
    let mut c = Command::new(exe);
    c.current_dir(dir)
        .env("LC_ALL", "C")
        .env("PATH", tools.path());
    for s in GIT_SETTINGS {
        c.args(["-c", s]);
    }
    c.arg("-c")
        .arg(format!("core.hooksPath={}", no_hooks.display()));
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

/// The filter config `git lfs install --local` writes into a repository:
/// git-lfs itself, which git then finds like any program it runs, outside
/// the files.
const STOCK_LFS: [(&str, &str); 2] = [
    ("filter.lfs.clean", "git-lfs clean -- %f"),
    ("filter.lfs.process", "git-lfs filter-process"),
];

/// Refuse a repository whose own config defines a filter driver: git runs
/// its program on the files as it hashes them, so they would hash as that
/// program says. Drivers from the user's global, the system or the command
/// line's config stay allowed (and run with a PATH outside the files), and
/// so does the stock Git LFS one. `config` is git running [`FILTERS`] in
/// the repository at `dir`.
fn refuse_own_filters(mut config: Command, dir: &Path) -> Result<()> {
    let out = config.output().map_err(|e| spawn_error(dir, &FILTERS, e))?;
    if out.status.code() == Some(1) && out.stdout.is_empty() {
        return Ok(()); // none at all
    }
    for line in finish(out, &FILTERS)?.lines() {
        let Some((scope, entry)) = line.split_once('\t') else {
            continue;
        };
        let (key, value) = entry.split_once(' ').unwrap_or((entry, ""));
        if !matches!(scope, "system" | "global" | "command") && !STOCK_LFS.contains(&(key, value)) {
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
    let tools = Tools::for_files(&top)?;
    let Snapshot { tree, ignored } = Repo::outer(&tools, &top).snapshot("")?;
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
    Ok(git_tree_artifact(object_format, tree, top, ignored))
}

/// A work tree as [`Repo::snapshot`] finds it.
struct Snapshot {
    /// The tree git would write with every change staged.
    tree: String,
    /// Ignored paths in it (directories collapsed), its nested repositories'
    /// included.
    ignored: Vec<String>,
}

/// A repository whose work tree is among the judged files: the judged one,
/// or one nested in it.
struct Repo<'a> {
    tools: &'a Tools,
    top: PathBuf,
    /// Nested: the user's `GIT_DIR`, `GIT_WORK_TREE` and `GIT_INDEX_FILE`
    /// name the outer repository, so they are dropped.
    nested: bool,
}

impl<'a> Repo<'a> {
    fn outer(tools: &'a Tools, top: &Path) -> Self {
        Self {
            tools,
            top: top.to_owned(),
            nested: false,
        }
    }

    fn git(&self, args: &[&str], index: Option<&Path>) -> Result<Command> {
        let mut c = git_in(self.tools, &self.top, args)?;
        if self.nested {
            c.env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE");
        }
        if let Some(i) = index {
            c.env("GIT_INDEX_FILE", i);
        }
        Ok(c)
    }

    fn out(&self, args: &[&str], index: Option<&Path>) -> Result<String> {
        let out = self.git(args, index)?.output();
        finish(out.map_err(|e| spawn_error(&self.top, args, e))?, args)
    }

    /// Run git with `input` on stdin.
    fn feed(&self, args: &[&str], index: Option<&Path>, input: &[u8]) -> Result<String> {
        let mut child = self
            .git(args, index)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| spawn_error(&self.top, args, e))?;
        let failed = |e: std::io::Error| Error::Local(format!("git {}: {e}", args[0]));
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input).map_err(failed)?;
        }
        finish(child.wait_with_output().map_err(failed)?, args)
    }

    /// The tree git would write for this work tree with every change
    /// staged, and its ignored paths, named under `at` (this repository's
    /// path in the judged one, with a trailing slash, or empty).
    ///
    /// Every file is hashed afresh, in a private index: the repository's own
    /// index says only which paths are tracked, never what they hold (its
    /// cache of sizes and times can be fooled by a restored time). A nested
    /// repository counts at its checked-out commit, so one whose files
    /// differ from that commit is refused, and its ignored files are named
    /// with the others.
    fn snapshot(&self, at: &str) -> Result<Snapshot> {
        refuse_own_filters(self.git(&FILTERS, None)?, &self.top)?;
        let tmp = crate::private_temp_dir("oss-verdict-index-")?;
        let index = tmp.path().join("index");
        let idx = Some(index.as_path());
        let tracked = self.out(&["ls-files", "-s", "-z"], None)?;
        self.feed(
            &["update-index", "-z", "--index-info"],
            idx,
            tracked.as_bytes(),
        )?;
        // Look at every file, including ones flagged assume-unchanged or
        // skip-worktree. One flag per call: given both, git applies only
        // the first.
        let paths = self.out(&["ls-files", "-z"], idx)?;
        for flag in ["--no-assume-unchanged", "--no-skip-worktree"] {
            self.feed(
                &["update-index", flag, "-z", "--stdin"],
                idx,
                paths.as_bytes(),
            )?;
        }
        self.out(&["add", "--all"], idx)?;
        let tree = self.out(&["write-tree"], idx)?.trim().to_owned();
        let mut ignored: Vec<String> = self
            .out(
                &[
                    "ls-files",
                    "-z",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "--directory",
                ],
                idx,
            )?
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(|p| format!("{at}{p}"))
            .collect();
        let staged = self.out(&["ls-files", "-s", "-z"], idx)?;
        for entry in staged.split('\0').filter(|e| e.starts_with("160000 ")) {
            let Some((_, path)) = entry.split_once('\t') else {
                continue;
            };
            let nested = Repo {
                tools: self.tools,
                top: self.top.join(path),
                nested: true,
            };
            if nested.top.join(".git").symlink_metadata().is_err() {
                continue; // not checked out: there are no files to see
            }
            let inner = nested.snapshot(&format!("{at}{path}/"))?;
            let commit = nested.out(&["rev-parse", "HEAD^{tree}"], None)?;
            if inner.tree != commit.trim() {
                return Err(Error::Usage(format!(
                    "{at}{path} is a nested repository with uncommitted changes, which the \
                     digest cannot see (it records only the nested commit). Commit them there, \
                     or remove them, then run again."
                )));
            }
            ignored.extend(inner.ignored);
        }
        Ok(Snapshot { tree, ignored })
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
