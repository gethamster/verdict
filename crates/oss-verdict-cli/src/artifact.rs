//! The digest of the artifact under evaluation: the project's files.
//!
//! **In a git work tree** (the directory or an ancestor has a `.git` entry)
//! the artifact is the whole work tree, as the tree git would write if every
//! change to files git does not ignore were staged: tracked files, including
//! ones that now match `.gitignore`, plus untracked files that are not
//! ignored. It is computed in a private index that takes only the list of
//! tracked paths from the real one, so every file's content is hashed afresh
//! and the real index is never touched (git does store the new blobs and
//! trees as loose objects, as `git add` would). No git hook runs.
//!
//! Then the files on disk are walked and matched against what was hashed:
//! every file and link that git does not ignore must be there, with the same
//! kind, executable bit and content, and nothing hashed may be missing from
//! disk. The content is hashed here from the bytes, as a git blob in the
//! repository's object format. It may differ from what git stored only for a
//! text file whose CRLF line endings git stores as LF, or a Git LFS file
//! stored as its pointer, and each is checked by making that LF form or
//! pointer here. Whatever made git see something else (its config, a filter,
//! a planted index, a `.git` it would not read) is refused instead of judged.
//!
//! What the walk found is also the record the files are held to after the
//! checks ([`changed_since`]): the disk is walked again and compared with it,
//! without asking git about the files, since the checks may have changed
//! `.git`.
//!
//! What the checks can see but the tree cannot hold is never silently left
//! out:
//! - a project directory that is not in the tree (for example ignored by the
//!   repository) is an error;
//! - a nested repository or submodule, at any depth, whose files differ from
//!   the commit the tree records for it is an error;
//! - ignored files present before the checks run (nested repositories'
//!   included), empty folders, files whose line endings git converts, and Git
//!   LFS files present only as pointers become limitations of the verdict.
//!
//! In a work tree git has to work: any git failure is an error, never a
//! silent switch to a manifest.
//!
//! **Elsewhere** it is a manifest of every file under the directory: path,
//! git-style mode and SHA-256 of the content (a symlink's target). Only the
//! directory's own `.git` is skipped. There are no ignore rules, so anyone
//! can recompute a manifest from the files alone.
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
use std::sync::Mutex;

/// Hashed into every artifact digest: never change it (rename:keep).
const DOMAIN: &str = "oss-verdict.artifact"; // rename:keep

/// The `-c` settings every git call uses. `core.fsmonitor=false` is the only
/// guard against a file-system monitor program; the others pin what the
/// repository's own config could change about which files git reads and how
/// (sparse checkout, replaced objects, its cache of file times, a
/// line-ending check that stops the hashing). Line endings themselves follow
/// the repository's attributes and the user's settings, so the tree is the
/// one git would commit.
pub const GIT_SETTINGS: &[&str] = &[
    "core.safecrlf=false",
    "core.fsmonitor=false",
    "core.untrackedCache=false",
    "core.checkStat=default",
    "core.trustctime=true",
    "core.useReplaceRefs=false",
    "core.sparseCheckout=false",
    "core.sparseCheckoutCone=false",
    "index.sparse=false",
];

/// On Unix, files have an executable bit and links are links: git records
/// them as they are, not as the repository says.
const UNIX_SETTINGS: &[&str] = if cfg!(unix) {
    &["core.fileMode=true", "core.symlinks=true"]
} else {
    &[]
};

/// The environment of every git call: no replaced objects, and no fetching
/// of objects a partial clone lacks.
const GIT_ENV: [(&str, &str); 3] = [
    ("LC_ALL", "C"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_NO_LAZY_FETCH", "1"),
];

/// The variables (`git rev-parse --local-env-vars`, less config) that would
/// point a nested repository's git at the outer repository.
const OUTER_REPO_VARS: [&str; 13] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// How many paths a report names before summarizing the rest.
const SHOWN: usize = 10;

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
    seen: Seen,
    /// For a work tree's files: what they were on disk when digested.
    binding: Option<Binding>,
}

/// The files as they were on disk when digested, to compare the disk with
/// after the checks without asking git about them again (the checks may
/// have changed `.git`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Binding {
    top: PathBuf,
    /// Every file and link the digest holds, by path from the top.
    files: BTreeMap<String, OnDisk>,
    /// Paths that were ignored (a folder ends with `/`), or `.git` folders
    /// git did not read.
    skip: Vec<String>,
    /// Nested repositories, by path from the top.
    nested: BTreeSet<String>,
}

/// A file or link as it is on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OnDisk {
    /// `120000` for a link, else `100755` or `100644` (always `100644` where
    /// files have no executable bit).
    mode: &'static str,
    /// The object format of its repository: `sha1` or `sha256`.
    format: &'static str,
    /// The id of a git blob of its bytes (a link's target), in `format`.
    id: String,
}

impl OnDisk {
    /// `path`, a file or link with metadata `meta`, read now.
    fn read(path: &Path, meta: &std::fs::Metadata, format: &'static str) -> Result<Self> {
        let io = |e: std::io::Error| Error::Local(format!("{}: {e}", path.display()));
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(path).map_err(io)?;
            let target = target.to_str().ok_or_else(|| {
                Error::Local(format!("{}: link targets must be UTF-8", path.display()))
            })?;
            // git writes a link's target with `/` on every system.
            let target = if cfg!(windows) {
                target.replace('\\', "/")
            } else {
                target.to_owned()
            };
            return Ok(Self {
                mode: "120000",
                format,
                id: blob_id(format, target.as_bytes()),
            });
        }
        let mut file = std::fs::File::open(path).map_err(io)?;
        let len = file.metadata().map_err(io)?.len();
        let mut h = Hasher::new(format);
        h.update(format!("blob {len}\0").as_bytes());
        let read = h.read_all(&mut file).map_err(io)?;
        Ok(Self {
            mode: if executable(meta) { "100755" } else { "100644" },
            format,
            // Changed while read: no blob has that id.
            id: if read == len { h.hex() } else { String::new() },
        })
    }
}

/// The git object formats this program can hash, by name.
fn object_format(name: &str) -> Result<&'static str> {
    match name {
        "sha1" => Ok("sha1"),
        "sha256" => Ok("sha256"),
        other => Err(Error::Local(format!(
            "the repository uses the git object format {other}, which this program cannot hash"
        ))),
    }
}

/// A hash in a git object format.
enum Hasher {
    Sha1(sha1::Sha1),
    Sha256(Sha256),
}

impl Hasher {
    /// `format` is one [`object_format`] returned.
    fn new(format: &str) -> Self {
        if format == "sha1" {
            Self::Sha1(sha1::Sha1::new())
        } else {
            Self::Sha256(Sha256::new())
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha1(h) => h.update(bytes),
            Self::Sha256(h) => h.update(bytes),
        }
    }

    /// Hash everything `r` gives; how many bytes that was.
    fn read_all(&mut self, r: &mut impl std::io::Read) -> std::io::Result<u64> {
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            match r.read(&mut buf) {
                Ok(0) => return Ok(total),
                Ok(n) => {
                    self.update(&buf[..n]);
                    total += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    fn hex(self) -> String {
        match self {
            Self::Sha1(h) => hex::encode(h.finalize()),
            Self::Sha256(h) => hex::encode(h.finalize()),
        }
    }
}

/// The id of a git blob holding `bytes`, in `format`.
fn blob_id(format: &str, bytes: &[u8]) -> String {
    let mut h = Hasher::new(format);
    h.update(format!("blob {}\0", bytes.len()).as_bytes());
    h.update(bytes);
    h.hex()
}

/// `bytes` with every CRLF made LF: what git stores for a text file it
/// converts.
fn to_lf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for (i, b) in bytes.iter().enumerate() {
        if !(*b == b'\r' && bytes.get(i + 1) == Some(&b'\n')) {
            out.push(*b);
        }
    }
    out
}

/// The Git LFS pointer for the content of `file`: what git stores for it.
fn lfs_pointer(file: &Path) -> std::io::Result<Vec<u8>> {
    let mut h = Hasher::new("sha256");
    let size = h.read_all(&mut std::fs::File::open(file)?)?;
    Ok(format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize {size}\n",
        h.hex()
    )
    .into_bytes())
}

/// What the checks can see but the digest does not hold, by path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Seen {
    ignored: Vec<String>,
    empty: Vec<String>,
    /// Entries named `.git` that are not a repository git reads.
    unread: Vec<String>,
    converted: Vec<String>,
    pointers: Vec<String>,
}

impl Seen {
    fn lists(&mut self) -> [&mut Vec<String>; 5] {
        [
            &mut self.ignored,
            &mut self.empty,
            &mut self.unread,
            &mut self.converted,
            &mut self.pointers,
        ]
    }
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
        &self.seen.ignored
    }

    /// The verdict's limitations for what the checks could see but the
    /// digest does not hold.
    pub fn limitations(&self) -> Vec<String> {
        let s = &self.seen;
        [
            (
                &s.ignored,
                "judged in a work tree with ignored files present, which the checks could read \
                 but the artifact digest does not cover",
            ),
            (
                &s.empty,
                "empty folders were present, which the checks could see but the artifact digest \
                 does not cover",
            ),
            (
                &s.unread,
                "folders named .git that git does not read as repositories were present, so the \
                 artifact digest does not cover what is in them",
            ),
            (
                &s.converted,
                "git converted the line endings of files whose bytes on disk differ from what \
                 the artifact digest holds",
            ),
            (
                &s.pointers,
                "Git LFS files were present only as pointers, so the checks saw the pointers, \
                 not the content they stand for",
            ),
        ]
        .into_iter()
        .filter(|(paths, _)| !paths.is_empty())
        .map(|(paths, what)| format!("{what}: {}", listed(paths)))
        .collect()
    }
}

/// `paths`, the first few named and the rest counted.
fn listed(paths: &[String]) -> String {
    let shown: Vec<&str> = paths.iter().take(SHOWN).map(String::as_str).collect();
    let more = paths.len() - shown.len();
    if more > 0 {
        format!("{} and {more} more", shown.join(", "))
    } else {
        shown.join(", ")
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
        seen: Seen::default(),
        binding: None,
    })
}

/// The files under `dir` that differ on disk from when `before` was
/// digested there. A work tree's files are compared with what was on disk
/// then, read from the disk alone: git is asked nothing about them, since
/// the checks may have changed `.git`. It is asked only which new paths it
/// ignores. A manifest is simply taken again.
pub fn changed_since(before: &Artifact, dir: &Path) -> Result<Vec<Change>> {
    match (&before.kind, &before.binding) {
        (_, Some(binding)) => binding.changes(),
        (Kind::Manifest { files: a }, None) => {
            let Kind::Manifest { files: b } = digest(dir, Source::Manifest)?.kind else {
                unreachable!("Source::Manifest digests a manifest")
            };
            let index = |fs: &[Entry]| -> BTreeMap<String, (&'static str, String)> {
                fs.iter()
                    .map(|e| (e.path.clone(), (e.mode, e.sha256.clone())))
                    .collect()
            };
            let (a, b) = (index(a), index(&b));
            let paths: BTreeSet<&String> = a
                .keys()
                .chain(b.keys())
                .filter(|p| a.get(*p) != b.get(*p))
                .collect();
            Ok(paths
                .into_iter()
                .map(|p| Change {
                    path: p.clone(),
                    how: match (a.contains_key(p), b.contains_key(p)) {
                        (false, _) => How::Created,
                        (_, false) => How::Deleted,
                        _ => How::Changed,
                    },
                })
                .collect())
        }
        (Kind::GitTree { .. }, None) => Err(Error::Local(
            "a commit's files have no copy on disk to compare with".into(),
        )),
    }
}

impl Binding {
    /// What differs on disk from this record: files changed or deleted, and
    /// new paths git does not ignore.
    fn changes(&self) -> Result<Vec<Change>> {
        // Folders that held recorded files: walked, not new.
        let held: BTreeSet<&str> = self
            .files
            .keys()
            .flat_map(|p| p.match_indices('/').map(move |(i, _)| &p[..i]))
            .chain(self.nested.iter().map(String::as_str))
            .collect();
        let skip: Vec<&str> = self.skip.iter().map(String::as_str).collect();
        let mut again = Rewalk {
            b: self,
            held: &held,
            skip: &skip,
            found: BTreeSet::new(),
            changes: Vec::new(),
            new: Vec::new(),
        };
        let mut dirs = vec![self.top.clone()];
        // New folders are looked into only when git does not ignore them.
        while !dirs.is_empty() {
            for dir in std::mem::take(&mut dirs) {
                again.dir(&dir)?;
            }
            for (path, folder) in self.not_ignored(std::mem::take(&mut again.new))? {
                if folder {
                    dirs.push(self.top.join(&path));
                } else {
                    again.changes.push(Change {
                        path,
                        how: How::Created,
                    });
                }
            }
        }
        let Rewalk {
            found, mut changes, ..
        } = again;
        changes.extend(
            self.files
                .keys()
                .filter(|p| !found.contains(*p))
                .map(|p| Change {
                    path: p.clone(),
                    how: How::Deleted,
                }),
        );
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(changes)
    }

    /// Of `paths` (each marked if a folder), the ones git does not ignore,
    /// asked of the repository each is in. Which files git tracks does not
    /// matter: these were not on disk before.
    fn not_ignored(&self, paths: Vec<(String, bool)>) -> Result<Vec<(String, bool)>> {
        if paths.is_empty() {
            return Ok(paths);
        }
        let tools = Tools::for_files(&self.top)?;
        let mut by_repo: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (path, _) in &paths {
            let repo = self
                .nested
                .iter()
                .filter(|n| {
                    path.strip_prefix(n.as_str())
                        .is_some_and(|r| r.starts_with('/'))
                })
                .max_by_key(|n| n.len())
                .map_or("", String::as_str);
            let inside = path[repo.len()..].trim_start_matches('/');
            by_repo.entry(repo).or_default().push(inside);
        }
        let mut ignored = BTreeSet::new();
        for (repo, inside) in by_repo {
            let r = Repo {
                tools: &tools,
                top: self.top.join(repo),
                nested: !repo.is_empty(),
            };
            let input: Vec<u8> = inside
                .iter()
                .flat_map(|p| [p.as_bytes(), b"\0"].concat())
                .collect();
            let args = ["check-ignore", "--no-index", "-z", "--stdin"];
            let out = r.output(&args, None, Some(&input))?;
            // 1: none of them is ignored.
            let text = if out.status.code() == Some(1) && out.stdout.is_empty() {
                String::new()
            } else {
                finish(out, &args)?
            };
            let prefix = if repo.is_empty() {
                String::new()
            } else {
                format!("{repo}/")
            };
            ignored.extend(
                text.split('\0')
                    .filter(|p| !p.is_empty())
                    .map(|p| format!("{prefix}{p}")),
            );
        }
        Ok(paths
            .into_iter()
            .filter(|(p, _)| !ignored.contains(p))
            .collect())
    }
}

/// The disk side of [`Binding::changes`].
struct Rewalk<'r> {
    b: &'r Binding,
    held: &'r BTreeSet<&'r str>,
    skip: &'r [&'r str],
    /// Recorded files still on disk.
    found: BTreeSet<String>,
    changes: Vec<Change>,
    /// Paths not in the record, each marked if a folder.
    new: Vec<(String, bool)>,
}

impl Rewalk<'_> {
    fn dir(&mut self, dir: &Path) -> Result<()> {
        let io = |p: &Path, e: std::io::Error| Error::Local(format!("{}: {e}", p.display()));
        let top = &self.b.top;
        let here = if dir == top {
            String::new()
        } else {
            rel_path(top, dir)?
        };
        for entry in std::fs::read_dir(dir).map_err(|e| io(dir, e))? {
            let entry = entry.map_err(|e| io(dir, e))?;
            let path = entry.path();
            let rel = rel_path(top, &path)?;
            let repo_git =
                entry.file_name() == ".git" && (here.is_empty() || self.b.nested.contains(&here));
            if repo_git || skipped(self.skip, &rel) {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).map_err(|e| io(&path, e))?;
            let ft = meta.file_type();
            if ft.is_dir() {
                if self.held.contains(rel.as_str()) {
                    self.dir(&path)?;
                } else {
                    // A new repository's .git is named, not looked into.
                    let folder = entry.file_name() != ".git";
                    self.new.push((rel, folder));
                }
                continue;
            }
            let Some(was) = self.b.files.get(&rel) else {
                self.new.push((rel, false));
                continue;
            };
            self.found.insert(rel.clone());
            let same = (ft.is_file() || ft.is_symlink())
                && OnDisk::read(&path, &meta, was.format)? == *was;
            if !same {
                self.changes.push(Change {
                    path: rel,
                    how: How::Changed,
                });
            }
        }
        Ok(())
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
        Seen::default(),
        None,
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
    seen: Seen,
    binding: Option<Binding>,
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
        seen,
        binding,
    }
}

/// The folder whose files make up the artifact: the top of the git work tree
/// holding `dir`, or `dir` itself.
pub fn root(dir: &Path) -> Result<PathBuf> {
    if in_work_tree(dir) {
        let top = git_out(dir, &["rev-parse", "--show-toplevel"], None)?;
        return Ok(PathBuf::from(top));
    }
    Ok(dir.to_owned())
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

/// git in `dir`, found and run with a PATH outside the files `tools` was made
/// for, with [`GIT_SETTINGS`] and [`GIT_ENV`], and no hooks: `core.hooksPath`
/// names a path under this program's own file, where no hook can exist.
fn git_in(tools: &Tools, dir: &Path, args: &[&str]) -> Result<Command> {
    let exe = if cfg!(windows) { "git.exe" } else { "git" };
    let Some(exe) = tools.find(exe).next() else {
        return Err(Error::Local(match tools.find_inside(exe).next() {
            Some(inside) => format!(
                "the only git on PATH is {}, among the files being judged, which may not supply \
                 it; put a git outside them on PATH",
                inside.display()
            ),
            None => "this is a git work tree, but git is not installed; install git, or pass a \
                     directory outside the work tree"
                .into(),
        }));
    };
    let no_hooks = std::env::current_exe()
        .map_err(|e| Error::Local(format!("finding this program, to keep git hooks off: {e}")))?;
    let mut c = Command::new(exe);
    c.current_dir(dir).env("PATH", tools.path()).envs(GIT_ENV);
    for s in GIT_SETTINGS.iter().chain(UNIX_SETTINGS) {
        c.args(["-c", s]);
    }
    c.arg("-c")
        .arg(format!("core.hooksPath={}", no_hooks.display()));
    c.args(args);
    Ok(c)
}

/// Run [`git`] to the end.
fn run_git(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<Output> {
    run(git(dir, args, index)?, None).map_err(|e| spawn_error(dir, args, e))
}

fn git_out(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<String> {
    finish(run_git(dir, args, index)?, args).map(|s| s.trim().to_owned())
}

/// git processes running now, and the private index folders in use, so a
/// stop signal can end them and leave nothing behind.
static RUNNING: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());
static INDEXES: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Kill every git this module is running and remove its private indexes.
/// For signal handlers and the panic hook.
pub fn stop_all() {
    let running = std::mem::take(&mut *RUNNING.lock().unwrap_or_else(|e| e.into_inner()));
    for pid in running {
        kill(pid);
    }
    let indexes = std::mem::take(&mut *INDEXES.lock().unwrap_or_else(|e| e.into_inner()));
    for dir in indexes {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A process git started, killed by [`stop_all`] until it is dropped.
struct Tracked<'a>(&'a Mutex<BTreeSet<u32>>, u32);

impl Drop for Tracked<'_> {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.1);
    }
}

/// Run `c` to the end, with `input` (if any) on its stdin. git runs in a
/// process group of its own on Unix, so stopping it stops what it started.
fn run(mut c: Command, input: Option<&[u8]>) -> std::io::Result<Output> {
    c.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    let mut child = c.spawn()?;
    RUNNING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(child.id());
    let _tracked = Tracked(&RUNNING, child.id());
    let stdin = child.stdin.take();
    // Written alongside the read, so a long output cannot block a long input.
    std::thread::scope(|s| {
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            s.spawn(move || stdin.write_all(input));
        }
        child.wait_with_output()
    })
}

#[cfg(unix)]
fn kill(pid: u32) {
    // SAFETY: killpg only sends a signal; a group already gone is ignored.
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
    }
}

#[cfg(windows)]
fn kill(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    // SAFETY: a handle this opens, used once and closed.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !process.is_null() {
            TerminateProcess(process, 1);
            CloseHandle(process);
        }
    }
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
    let tools = Tools::for_files(dir)?;
    let out = |cwd: &Path, args: &[&str]| -> Result<String> {
        let o = run(git_in(&tools, cwd, args)?, None).map_err(|e| spawn_error(cwd, args, e))?;
        finish(o, args).map(|s| s.trim().to_owned())
    };
    let top = PathBuf::from(out(dir, &["rev-parse", "--show-toplevel"])?);
    // The project directory relative to the top, with a trailing slash.
    let prefix = out(dir, &["rev-parse", "--show-prefix"])?;
    let inside = out(dir, &["rev-parse", "--is-inside-work-tree"])? == "true";
    let holds = match (dir.canonicalize(), top.canonicalize()) {
        (Ok(d), Ok(t)) => d.starts_with(&t) && t.join(".git").symlink_metadata().is_ok(),
        _ => false,
    };
    if !inside || !holds {
        return Err(Error::Usage(format!(
            "git takes the work tree of {} to be {}, which is not a folder holding it with \
             its .git (core.worktree or GIT_WORK_TREE points elsewhere), so the digest would \
             not describe these files. Judge a plain checkout.",
            dir.display(),
            top.display()
        )));
    }
    let Snapshot {
        tree,
        seen,
        files,
        nested,
    } = Repo::outer(&tools, &top).snapshot("")?;
    let skip = seen.ignored.iter().chain(&seen.unread).cloned().collect();
    let binding = Binding {
        top: top.clone(),
        files,
        skip,
        nested,
    };
    let object_format = out(&top, &["rev-parse", "--show-object-format"])?;
    if !prefix.is_empty() {
        let entry = out(&top, &["ls-tree", "--name-only", &tree, "--", &prefix])?;
        if entry.is_empty() {
            return Err(Error::Usage(format!(
                "{} is not part of the files git sees in {} (is it ignored?), so no digest \
                 would cover it. Judge it from outside that repository, or stop ignoring it.",
                dir.display(),
                top.display()
            )));
        }
    }
    Ok(git_tree_artifact(
        object_format,
        tree,
        top,
        seen,
        Some(binding),
    ))
}

/// A work tree as [`Repo::snapshot`] finds it. Paths are from the judged
/// repository's top.
struct Snapshot {
    /// The tree git would write with every change staged.
    tree: String,
    /// What the checks can see but the tree does not hold, its nested
    /// repositories' included.
    seen: Seen,
    /// The files on disk, as [`Binding::files`] holds them.
    files: BTreeMap<String, OnDisk>,
    /// Nested repositories.
    nested: BTreeSet<String>,
}

/// What a repository's content check needs to know. Paths are from its top.
struct Known<'k> {
    format: &'static str,
    /// Text files git stores with LF where the disk has CRLF.
    crlf: &'k BTreeSet<String>,
    /// Files with the `filter=lfs` attribute.
    lfs: &'k BTreeSet<String>,
}

/// The config keys a repository may not set for itself (its own or its
/// worktree's config), since they change what git hashes for the files or
/// run a program on them; and the values the stock Git LFS setup writes,
/// which it may.
const OWN_CONFIG: &str = r"^(filter\..+\.(clean|process)|lfs\..+|core\.(attributesfile|autocrlf|eol)|extensions\.partialclone|remote\..+\.promisor)$";
const STOCK_LFS: [(&str, &str); 4] = [
    ("filter.lfs.clean", "git-lfs clean -- %f"),
    ("filter.lfs.process", "git-lfs filter-process"),
    ("filter.lfs.process", "git-lfs filter-process --skip"),
    ("lfs.repositoryformatversion", "0"),
];

/// The start of a Git LFS pointer file.
const LFS_POINTER: &[u8] = b"version https://git-lfs.github.com/spec/v1\n";

/// A repository whose work tree is among the judged files: the judged one,
/// or one nested in it.
struct Repo<'a> {
    tools: &'a Tools,
    top: PathBuf,
    /// Nested: the user's variables naming a repository ([`OUTER_REPO_VARS`])
    /// name the outer one, so they are dropped.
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
        // Case as the file system has it, whatever the repository says.
        let insensitive = self.top.join(".GIT").symlink_metadata().is_ok();
        let case = format!("core.ignoreCase={insensitive}");
        let args: Vec<&str> = ["-c", case.as_str()]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        let mut c = git_in(self.tools, &self.top, &args)?;
        if self.nested {
            for var in OUTER_REPO_VARS {
                c.env_remove(var);
            }
        }
        if let Some(i) = index {
            c.env("GIT_INDEX_FILE", i);
        }
        Ok(c)
    }

    fn output(&self, args: &[&str], index: Option<&Path>, input: Option<&[u8]>) -> Result<Output> {
        run(self.git(args, index)?, input).map_err(|e| spawn_error(&self.top, args, e))
    }

    fn out(&self, args: &[&str], index: Option<&Path>) -> Result<String> {
        finish(self.output(args, index, None)?, args)
    }

    fn feed(&self, args: &[&str], index: Option<&Path>, input: &[u8]) -> Result<String> {
        finish(self.output(args, index, Some(input))?, args)
    }

    /// The tree git would write for this work tree with every change
    /// staged, and what the checks can see beyond it, named under `at` (this
    /// repository's path in the judged one, with a trailing slash, or empty).
    /// An error in a nested repository names it.
    fn snapshot(&self, at: &str) -> Result<Snapshot> {
        self.take_snapshot(at).map_err(|e| match e {
            Error::Usage(m) | Error::Local(m)
                if self.nested && !m.starts_with("in the nested repository") =>
            {
                Error::Usage(format!(
                    "in the nested repository {}: {m}",
                    at.trim_end_matches('/')
                ))
            }
            e => e,
        })
    }

    fn take_snapshot(&self, at: &str) -> Result<Snapshot> {
        self.refuse_own_config()?;
        let tmp = crate::private_temp_dir("oss-verdict-index-")?;
        let _kept = Kept::new(tmp.path());
        let index = tmp.path().join("index");
        let idx = Some(index.as_path());
        // Only which paths are tracked comes from the real index; their
        // content, and git's cache of sizes and times, do not.
        let tracked = self.out(&["ls-files", "-s", "-z"], None)?;
        let unmerged: Vec<String> = entries(&tracked)
            .filter(|e| e.stage != "0")
            .map(|e| format!("{at}{}", e.path))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !unmerged.is_empty() {
            return Err(Error::Usage(format!(
                "these files have unresolved merge conflicts, so they have no one content to \
                 judge: {}. Resolve them, then run again.",
                listed(&unmerged)
            )));
        }
        self.feed(
            &["update-index", "-z", "--index-info"],
            idx,
            tracked.as_bytes(),
        )?;
        let mut seen = Seen::default();
        let lfs = self.attributes(idx, &mut seen)?;
        let added = self.output(&["add", "--all"], idx, None)?;
        if !added.status.success() {
            let err = String::from_utf8_lossy(&added.stderr);
            if let Some(line) = err
                .lines()
                .find(|l| l.contains("does not have a commit checked out"))
            {
                return Err(Error::Usage(format!(
                    "a nested repository has no commit checked out ({}), so the digest could \
                     not record it. Commit in it, or remove its .git, then run again.",
                    line.trim_start_matches("error: ")
                )));
            }
            finish(added, &["add"])?;
        }
        let tree = self.out(&["write-tree"], idx)?.trim().to_owned();
        let staged = self.out(&["ls-files", "-s", "-z"], idx)?;
        let staged: Vec<IndexEntry> = entries(&staged).collect();
        seen.ignored = self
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
            .map(str::to_owned)
            .collect();
        let crlf = self.converted(idx)?;
        let format = object_format(
            self.out(&["rev-parse", "--show-object-format"], None)?
                .trim(),
        )?;
        let mut nested_tops = BTreeSet::new();
        let mut inner_seen = Vec::new();
        for gitlink in staged.iter().filter(|e| e.mode == "160000") {
            let nested = Repo {
                tools: self.tools,
                top: self.top.join(gitlink.path),
                nested: true,
            };
            if nested.top.join(".git").symlink_metadata().is_err() {
                continue; // not checked out: no files may be there (see below)
            }
            nested_tops.insert(gitlink.path.to_owned());
            let inner = nested.snapshot(&format!("{at}{}/", gitlink.path))?;
            nested.check_commit(gitlink, &inner.tree, &format!("{at}{}", gitlink.path))?;
            inner_seen.push(inner);
        }
        let known = Known {
            format,
            crlf: &crlf,
            lfs: &lfs,
        };
        let own = self.backstop(at, &staged, &nested_tops, &known, &mut seen)?;
        // This repository's paths, named from the judged one's top; nested
        // ones' already are.
        for list in seen.lists() {
            for p in list.iter_mut() {
                *p = format!("{at}{p}");
            }
        }
        let mut files: BTreeMap<String, OnDisk> = own
            .into_iter()
            .map(|(path, entry)| (format!("{at}{path}"), entry))
            .collect();
        let mut nested: BTreeSet<String> = nested_tops.iter().map(|n| format!("{at}{n}")).collect();
        for mut inner in inner_seen {
            for (mine, theirs) in seen.lists().into_iter().zip(inner.seen.lists()) {
                mine.append(theirs);
            }
            files.append(&mut inner.files);
            nested.append(&mut inner.nested);
        }
        Ok(Snapshot {
            tree,
            seen,
            files,
            nested,
        })
    }

    /// Refuse what the repository's own config (or its worktree's) sets that
    /// changes what git hashes or runs a program on the files, and
    /// attributes it keeps outside the files.
    fn refuse_own_config(&self) -> Result<()> {
        let check = self.git(
            &["rev-parse", "--is-inside-work-tree", "--show-toplevel"],
            None,
        )?;
        let found = finish(
            run(check, None).map_err(|e| spawn_error(&self.top, &["rev-parse"], e))?,
            &["rev-parse"],
        )?;
        let mut lines = found.lines();
        let (inside, top) = (lines.next(), lines.next().map(PathBuf::from));
        let same = match (top.map(|t| t.canonicalize()), self.top.canonicalize()) {
            (Some(Ok(t)), Ok(mine)) => t == mine,
            _ => false,
        };
        if inside != Some("true") || !same {
            return Err(Error::Usage(format!(
                "git takes the work tree of the repository at {} to be somewhere else \
                 (core.worktree points elsewhere), so the digest would not describe its files",
                self.top.display()
            )));
        }
        let args = ["config", "-z", "--show-scope", "--get-regexp", OWN_CONFIG];
        let out = self.output(&args, None, None)?;
        if !(out.status.code() == Some(1) && out.stdout.is_empty()) {
            let text = finish(out, &args)?;
            let mut fields = text.split('\0');
            while let Some(scope) = fields.next().filter(|s| !s.is_empty()) {
                let entry = fields.next().ok_or_else(|| {
                    Error::Local("git config printed a setting it did not finish".into())
                })?;
                let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
                let allowed = matches!(scope, "system" | "global" | "command")
                    || STOCK_LFS.contains(&(key, value));
                if !allowed {
                    return Err(Error::Usage(format!(
                        "the git repository at {} sets {key} in its own config, which can change \
                         what git hashes for the files or run a program on them. Move it to your \
                         global git config, or remove it, then run again.",
                        self.top.display()
                    )));
                }
            }
        }
        let attributes = self
            .out(
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "info/attributes",
                ],
                None,
            )?
            .trim()
            .to_owned();
        let text = std::fs::read_to_string(&attributes).unwrap_or_default();
        if text.lines().any(|l| {
            let l = l.trim();
            !l.is_empty() && !l.starts_with('#')
        }) {
            return Err(Error::Usage(format!(
                "{attributes} sets git attributes for the files from outside them. Move them \
                 to a .gitattributes file, or remove it, then run again."
            )));
        }
        Ok(())
    }

    /// Before git hashes anything: refuse attributes that make it hash
    /// something other than the file (`ident`, `working-tree-encoding`), and
    /// note Git LFS files that are only pointers on disk. The paths are the
    /// ones `git add --all` would look at. Returns the Git LFS files.
    fn attributes(&self, index: Option<&Path>, seen: &mut Seen) -> Result<BTreeSet<String>> {
        let mut lfs = BTreeSet::new();
        let paths = self.out(
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
            index,
        )?;
        let input = paths.into_bytes();
        if input.is_empty() {
            return Ok(lfs);
        }
        let args = [
            "check-attr",
            "-z",
            "--stdin",
            "ident",
            "working-tree-encoding",
            "filter",
        ];
        let text = self.feed(&args, None, &input)?;
        let fields: Vec<&str> = text.split('\0').collect();
        for t in fields.chunks(3).filter(|t| t.len() == 3) {
            let (path, attr, value) = (t[0], t[1], t[2]);
            let set = !matches!(value, "unspecified" | "unset");
            match attr {
                "ident" | "working-tree-encoding" if set => {
                    return Err(Error::Usage(format!(
                        "{path} has the {attr} attribute, so git would hash something other \
                         than the file. Remove it from the attributes, then run again."
                    )))
                }
                "filter" if value == "lfs" => {
                    lfs.insert(path.to_owned());
                    let mut head = [0u8; LFS_POINTER.len()];
                    let file = std::fs::File::open(self.top.join(path));
                    let read = file.and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head));
                    if read.is_ok() && head == LFS_POINTER {
                        seen.pointers.push(path.to_owned());
                    }
                }
                _ => {}
            }
        }
        Ok(lfs)
    }

    /// The text files git stores with LF where the disk has CRLF (`mixed`
    /// is CRLF and LF), under the settings this repository may use: the
    /// attributes in its files, and system, global and command-line config.
    fn converted(&self, index: Option<&Path>) -> Result<BTreeSet<String>> {
        let text = self.out(&["ls-files", "--eol", "-z"], index)?;
        let mut crlf = BTreeSet::new();
        for record in text.split('\0').filter(|r| !r.is_empty()) {
            let (info, path) = record.split_once('\t').ok_or_else(|| {
                Error::Local(format!(
                    "git ls-files --eol printed {record:?}, which this program cannot read"
                ))
            })?;
            let mut info = info.split_whitespace();
            if info.next() == Some("i/lf") && matches!(info.next(), Some("w/crlf" | "w/mixed")) {
                crlf.insert(path.to_owned());
            }
        }
        Ok(crlf)
    }

    /// The nested repository's files must be the commit the outer tree
    /// records for it: `gitlink`'s, which must be its checked-out one.
    fn check_commit(&self, gitlink: &IndexEntry, tree: &str, named: &str) -> Result<()> {
        let head = self.output(&["rev-parse", "--verify", "--quiet", "HEAD"], None, None)?;
        let head = String::from_utf8_lossy(&head.stdout).trim().to_owned();
        if head != gitlink.id {
            return Err(Error::Usage(format!(
                "{named} is a nested repository with no commit checked out, or not the one \
                 the outer repository records for it, so the digest could not record it. \
                 Commit in it, or check out that commit, then run again."
            )));
        }
        let recorded = self.out(&["rev-parse", &format!("{}^{{tree}}", gitlink.id)], None)?;
        let recorded = recorded.trim();
        if recorded != tree {
            let changed = self.out(&["diff-tree", "-r", "--name-only", recorded, tree], None)?;
            let changed: Vec<String> = changed.lines().map(|p| format!("{named}/{p}")).collect();
            return Err(Error::Usage(format!(
                "{named} is a nested repository with uncommitted changes, which the digest \
                 cannot see (it records only the nested commit): {}. Commit them there, or \
                 remove them, then run again.",
                listed(&changed)
            )));
        }
        Ok(())
    }

    /// Walk the files on disk and match them against what git hashed: every
    /// file and link git does not ignore must be staged with the same kind,
    /// executable bit and content, and every staged one must be on disk.
    /// The content is hashed here, from the bytes; it may differ from git's
    /// only where git converts line endings or stores a Git LFS pointer, and
    /// each of those is checked here too. Note empty folders and `.git`
    /// entries that are not a nested repository. Returns the files on disk,
    /// by path from this repository's top.
    fn backstop(
        &self,
        at: &str,
        staged: &[IndexEntry],
        nested: &BTreeSet<String>,
        known: &Known,
        seen: &mut Seen,
    ) -> Result<BTreeMap<String, OnDisk>> {
        let staged: BTreeMap<&str, &IndexEntry> = staged.iter().map(|e| (e.path, e)).collect();
        let ignored: Vec<&str> = seen.ignored.iter().map(String::as_str).collect();
        let mut wrong = Vec::new();
        let mut found = BTreeMap::new();
        let mut walk = Walk {
            top: &self.top,
            at,
            staged: &staged,
            known,
            nested,
            ignored: &ignored,
            wrong: &mut wrong,
            found: &mut found,
            empty: &mut seen.empty,
            unread: &mut seen.unread,
            converted: &mut seen.converted,
        };
        walk.dir(&self.top)?;
        for (path, entry) in &staged {
            if entry.mode != "160000" && !found.contains_key(*path) {
                wrong.push(format!("{at}{path} (hashed, but not on disk)"));
            }
        }
        if !wrong.is_empty() {
            return Err(Error::Usage(format!(
                "the files on disk and what git hashed for them disagree, so the digest would not \
                 describe the files: {}. Judge a plain checkout, or fix what makes git see the \
                 files differently.",
                listed(&wrong)
            )));
        }
        Ok(found)
    }
}

/// A private index folder in use, removed by [`stop_all`] until dropped.
struct Kept(PathBuf);

impl Kept {
    fn new(dir: &Path) -> Self {
        INDEXES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(dir.to_owned());
        Self(dir.to_owned())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        INDEXES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// One line of `git ls-files -s -z`.
struct IndexEntry<'a> {
    mode: &'a str,
    id: &'a str,
    stage: &'a str,
    path: &'a str,
}

fn entries(text: &str) -> impl Iterator<Item = IndexEntry<'_>> {
    text.split('\0').filter_map(|record| {
        let (info, path) = record.split_once('\t')?;
        let mut info = info.split(' ');
        Some(IndexEntry {
            mode: info.next()?,
            id: info.next()?,
            stage: info.next()?,
            path,
        })
    })
}

/// The disk side of [`Repo::backstop`].
struct Walk<'w> {
    top: &'w Path,
    /// The repository's path in the judged one, for messages.
    at: &'w str,
    staged: &'w BTreeMap<&'w str, &'w IndexEntry<'w>>,
    known: &'w Known<'w>,
    nested: &'w BTreeSet<String>,
    ignored: &'w [&'w str],
    wrong: &'w mut Vec<String>,
    found: &'w mut BTreeMap<String, OnDisk>,
    empty: &'w mut Vec<String>,
    unread: &'w mut Vec<String>,
    converted: &'w mut Vec<String>,
}

impl Walk<'_> {
    fn dir(&mut self, dir: &Path) -> Result<()> {
        let io = |p: &Path, e: std::io::Error| Error::Local(format!("{}: {e}", p.display()));
        let mut any = false;
        for entry in std::fs::read_dir(dir).map_err(|e| io(dir, e))? {
            any = true;
            let entry = entry.map_err(|e| io(dir, e))?;
            let path = entry.path();
            let rel = rel_path(self.top, &path)?;
            if dir == self.top && rel == ".git" {
                continue;
            }
            if self.nested.contains(&rel) || skipped(self.ignored, &rel) {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).map_err(|e| io(&path, e))?;
            let ft = meta.file_type();
            if entry.file_name() == ".git" {
                self.unread.push(rel);
            } else if ft.is_dir() {
                self.dir(&path)?;
            } else {
                self.file(&path, rel, &meta)?;
            }
        }
        let rel = rel_path(self.top, dir)?;
        let gitlink = self
            .staged
            .get(rel.as_str())
            .is_some_and(|e| e.mode == "160000");
        if !any && dir != self.top && !gitlink {
            self.empty.push(format!("{rel}/"));
        }
        Ok(())
    }

    /// Match a file or link on disk against what git staged for it.
    fn file(&mut self, path: &Path, rel: String, meta: &std::fs::Metadata) -> Result<()> {
        let at = self.at;
        let Some(entry) = self.staged.get(rel.as_str()) else {
            self.wrong
                .push(format!("{at}{rel} (on disk, but git did not hash it)"));
            return Ok(());
        };
        let ft = meta.file_type();
        let kind = match entry.mode {
            "120000" => ft.is_symlink() || (cfg!(windows) && ft.is_file()),
            "100755" => ft.is_file() && (cfg!(windows) || executable(meta)),
            "100644" => ft.is_file() && (cfg!(windows) || !executable(meta)),
            _ => false,
        };
        let format = self.known.format;
        if !kind {
            self.wrong.push(format!(
                "{at}{rel} (its kind or executable bit is not what git hashed)"
            ));
            // Not read (it may be a pipe), and not named again as missing.
            let unread = OnDisk {
                mode: "",
                format,
                id: String::new(),
            };
            self.found.insert(rel, unread);
            return Ok(());
        }
        let disk = OnDisk::read(path, meta, format)?;
        let io = |e: std::io::Error| Error::Local(format!("{}: {e}", path.display()));
        let same = if disk.id == entry.id {
            true
        } else if self.known.crlf.contains(&rel)
            && blob_id(format, &to_lf(&std::fs::read(path).map_err(io)?)) == entry.id
        {
            self.converted.push(rel.clone());
            true
        } else {
            self.known.lfs.contains(&rel)
                && blob_id(format, &lfs_pointer(path).map_err(io)?) == entry.id
        };
        if !same {
            self.wrong
                .push(format!("{at}{rel} (its content is not what git hashed)"));
        }
        self.found.insert(rel, disk);
        Ok(())
    }
}

/// Under one of `skip`, paths git listed as ignored (a folder ends with `/`)
/// and `.git` folders it does not read.
fn skipped(skip: &[&str], rel: &str) -> bool {
    skip.iter().any(|i| match i.strip_suffix('/') {
        Some(dir) => rel == dir || rel.starts_with(i),
        None => rel == *i || rel.strip_prefix(*i).is_some_and(|r| r.starts_with('/')),
    })
}

/// `path` relative to `top`, `/`-separated.
fn rel_path(top: &Path, path: &Path) -> Result<String> {
    let rel = path
        .strip_prefix(top)
        .map_err(|_| Error::Local(format!("{} is outside {}", path.display(), top.display())))?;
    rel.to_str()
        .map(|r| r.replace('\\', "/"))
        .ok_or_else(|| Error::Local(format!("{}: file names must be UTF-8", path.display())))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<Entry>) -> Result<()> {
    let io = |p: &Path, e: std::io::Error| Error::Local(format!("{}: {e}", p.display()));
    for entry in std::fs::read_dir(dir).map_err(|e| io(dir, e))? {
        let entry = entry.map_err(|e| io(dir, e))?;
        if dir == root && entry.file_name() == ".git" {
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
