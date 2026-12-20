//! The digest of the artifact under evaluation: the bytes of the project's
//! files, exactly as they sit on disk.
//!
//! The judged files are everything under the judged root (the top of the git
//! work tree holding the project, else the project directory). They are
//! walked here and hashed as they are: every regular file and symlink (a
//! symlink by its target) and every empty folder, by path, kind, executable
//! bit and SHA-256. Git is asked only which untracked files it ignores (in
//! the judged repository and in each one nested in it), so nothing git
//! converts, filters, expands or caches can change the digest: it names the
//! bytes the checks read.
//!
//! Left out: each repository's own `.git`; ignored files, pipes, sockets and
//! devices, and what cannot be read, which are named as limitations. Also
//! named: empty folders git doesn't track, submodules not checked out, and
//! Git LFS pointer files (the checks saw pointers, not content). A name that
//! is not UTF-8 and not ignored is refused: no entry could name it.
//!
//! After the checks the disk is walked again and compared with what was
//! hashed ([`changed_since`]), asking git only whether new paths are ignored.
//! An empty folder a check made is its output, as an ignored file is.
//!
//! A file is read again only when it may have changed: when its status
//! (device, inode, size, mode, and modification and change times) is not
//! what it was when its bytes were hashed, or its times are too close to
//! that reading to tell (see [`crate::cache`]). That spares the second read
//! after the checks, and, with a cache folder ([`digest_with`]), the first
//! read in a later run. The status never comes from git's index.
//!
//! Outside a work tree, or with [`Source::Manifest`], git is not used: nothing
//! is ignored, and nested repositories' `.git` folders are left out and named.
//!
//! A work tree with no index, such as an unpacked `git archive` with a new
//! `.git`, has no tracked files, so git calls every file its rules match
//! ignored. A [`TrackedList`] names the files the commit tracks: a file it
//! names is hashed even when git ignores it, as a file in the index is.
//!
//! The digest is `sha256:` of `oss-verdict.artifact`, a zero byte and the
//! canonical JSON (RFC 8785) of the manifest. See `docs/verdict-predicate-v1.md`
//! for how to recompute it.

use crate::cache::{self, Hashed, Hashes, Stamp};
use crate::tools::Tools;
use crate::{Error, Result};
use oss_verdict_schema::jcs;
use ring::digest::{Context, SHA256};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, OnceLock};

/// Hashed into every artifact digest: never change it (rename:keep).
const DOMAIN: &str = "oss-verdict.artifact"; // rename:keep

/// The manifest's version: 2 hashes the bytes on disk, with empty folders.
const DIGEST_VERSION: u32 = 2;

/// Hashed into every inputs digest: never change it (rename:keep).
const INPUTS_DOMAIN: &str = "oss-verdict.inputs"; // rename:keep

/// The version of an inputs digest's body.
const INPUTS_VERSION: u32 = 1;

/// The `-c` settings every git call uses: no file-system monitor, no fetching
/// (`protocol.allow=never`, so no transport program runs), and nothing the
/// repository's own config could change about which files git lists.
pub const GIT_SETTINGS: &[&str] = &[
    "core.fsmonitor=false",
    "core.untrackedCache=false",
    "core.useReplaceRefs=false",
    "core.sparseCheckout=false",
    "core.sparseCheckoutCone=false",
    "index.sparse=false",
    "protocol.allow=never",
];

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

/// Git LFS pointer files are smaller than this.
const LFS_POINTER_MAX: u64 = 1024;

/// The mode of an empty folder's entry.
const FOLDER: &str = "040000";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Ignored files left out in a work tree, as git says; otherwise plain.
    Auto,
    /// Never asks git: nothing is ignored.
    Manifest,
}

/// The files under evaluation. Built only in this module, so the digest and
/// what it was computed from always agree.
#[derive(Debug, Clone)]
pub struct Artifact {
    digest: String,
    entries: Vec<Entry>,
    seen: Seen,
    /// What the entries were read from, to compare after the checks.
    binding: Binding,
    /// The commit checked out (or exported), if any: informational.
    commit: Option<String>,
    // Historical checks read the same checkout as the manifest. Raw Git
    // blobs can differ after line-ending conversion or an LFS checkout.
    export: Option<std::sync::Arc<Export>>,
}

#[derive(Debug)]
struct Export {
    _kept: Kept,
    _directory: tempfile::TempDir,
    files: PathBuf,
}

impl Eq for Artifact {}

impl PartialEq for Artifact {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest
            && self.entries == other.entries
            && self.seen == other.seen
            && self.binding == other.binding
            && self.commit == other.commit
    }
}

/// One file, symlink or empty folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// From the judged root, `/`-separated.
    pub path: String,
    /// `100644`, `100755` (owner may execute), `120000` (symlink) or
    /// `040000` (empty folder).
    pub mode: &'static str,
    /// Of the bytes (a symlink's target); none for a folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// What a check's declared `inputs` cover in an artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inputs {
    /// The inputs digest ([`Artifact::inputs_digest`]).
    pub digest: String,
    /// How many files, symlinks and empty folders the inputs cover together.
    pub entries: usize,
    /// The inputs that cover none, as declared: a name nothing has yet, or
    /// a misspelled one.
    pub empty: Vec<String>,
}

/// What the checks can see but the digest does not hold, by path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Seen {
    ignored: Vec<String>,
    pointers: Vec<String>,
    /// Submodules with no checkout.
    unchecked: Vec<String>,
    /// Pipes, sockets and devices.
    special: Vec<String>,
    /// Folders and files that could not be read.
    unreadable: Vec<String>,
    /// Without git: nested repositories' `.git` folders.
    skipped_git: Vec<String>,
    /// Empty folders (hashed): git keeps none, so a checkout has none.
    empty: Vec<String>,
}

/// The files a commit tracks, for a work tree whose git has no index to say
/// so: paths from the judged root, written with `/`. A file or symlink of
/// one of these names is judged even when git ignores it. A name nothing
/// has, or that a folder has, changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackedList {
    paths: Vec<String>,
}

impl TrackedList {
    /// The list in `file`: one path per line. Empty lines are skipped, and a
    /// `\r` that ends a line is not part of the name. Nothing else is read
    /// into a line: no pattern, and no quoting, so a line that starts with
    /// `"`, as git's quoted form of a name does, is refused.
    pub fn read(file: &Path) -> Result<Self> {
        let bytes = std::fs::read(file).map_err(|e| {
            Error::Usage(format!(
                "the tracked list {} cannot be read: {e}",
                file.display()
            ))
        })?;
        Self::parse(&bytes).map_err(|problem| {
            Error::Usage(format!("the tracked list {}: {problem}", file.display()))
        })
    }

    /// The list `bytes` hold, or what is wrong with its first bad line.
    fn parse(bytes: &[u8]) -> std::result::Result<Self, String> {
        let mut paths = Vec::new();
        for (n, line) in bytes.split(|b| *b == b'\n').enumerate() {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                continue;
            }
            let n = n + 1;
            let Ok(path) = std::str::from_utf8(line) else {
                return Err(format!(
                    "line {n} ({:?}) is not UTF-8, so it names no judged file",
                    String::from_utf8_lossy(line)
                ));
            };
            if path.starts_with('"') {
                // Read as a name it would match no file, and the file it
                // stands for would silently not be judged.
                return Err(format!(
                    "line {n} ({path}) starts with `\"`: git writes a name that way when it \
                     holds a character it quotes, and a quoted name is not read. Make the list \
                     with `git -c core.quotePath=false ls-tree -r --name-only HEAD`, which \
                     writes names that are not ASCII as they are; a name that holds `\"`, \
                     `\\` or a control character is quoted even then and cannot be listed"
                ));
            }
            if let Some(problem) = tracked_path_problem(path) {
                return Err(format!(
                    "line {n} ({path:?}) {problem}; give each file's path from the top of the \
                     judged files, as `git ls-tree -r --name-only` prints it"
                ));
            }
            paths.push(path.to_owned());
        }
        Ok(Self { paths })
    }
}

/// Why a tracked list may not hold `path`, if it may not: only a path that
/// stays under the judged root, whatever is on disk.
fn tracked_path_problem(path: &str) -> Option<&'static str> {
    use std::path::Component;
    let p = Path::new(path);
    if p.is_absolute() || path.starts_with('/') {
        Some("is absolute")
    } else if cfg!(windows) && path.contains('\\') {
        Some("holds a `\\`; write it with `/`")
    } else if path.split('/').any(|c| c == "." || c == "..")
        || p.components().any(|c| matches!(c, Component::Prefix(_)))
    {
        Some("holds `.`, `..` or a drive")
    } else {
        None
    }
}

impl Artifact {
    /// `sha256:<hex>`.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// The manifest, sorted by path.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The commit checked out where the files were read, or exported for
    /// them; not part of the identity.
    pub fn commit(&self) -> Option<&str> {
        self.commit.as_deref()
    }

    pub(crate) fn judged_dir<'a>(&'a self, worktree: &'a Path) -> &'a Path {
        self.export.as_ref().map_or(worktree, |x| x.files.as_path())
    }

    /// Ignored paths (folders collapsed), which the checks can see but the
    /// digest does not cover.
    pub fn ignored(&self) -> &[String] {
        &self.seen.ignored
    }

    /// The digest of the part of these files a check declares as its
    /// `inputs`: `sha256:` of `oss-verdict.inputs`, a zero byte and the
    /// canonical JSON of `{"digest_version": 1, "kind": "inputs", "entries":
    /// […]}`, the manifest's entries that are an input or under one, each
    /// with its path from the project folder `dir` instead of the judged
    /// root. An input covers the file or empty folder of that name and
    /// everything under a folder of that name, spelled as on disk; one that
    /// names nothing covers nothing. What the manifest leaves out, such as
    /// ignored files, is not covered either.
    pub fn inputs_digest(&self, dir: &Path, inputs: &[String]) -> Result<String> {
        Ok(self.inputs(dir, inputs)?.digest)
    }

    /// [`Artifact::inputs_digest`] for a check's `inputs`, with how many of
    /// these files they cover and which of them cover none.
    pub fn inputs(&self, dir: &Path, inputs: &[String]) -> Result<Inputs> {
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
        let root = &self.binding.root;
        let prefix = real(dir)
            .strip_prefix(real(root))
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            .map_err(|_| {
                Error::Local(format!(
                    "{} is not among the files digested at {}, so its checks' inputs cannot be \
                     found",
                    dir.display(),
                    root.display()
                ))
            })?;
        let mut covers = vec![false; inputs.len()];
        let mut entries: Vec<Entry> = Vec::new();
        for e in &self.entries {
            let Some(path) = from_folder(&prefix, &e.path) else {
                continue;
            };
            let mut covered = false;
            for (input, covers) in inputs.iter().zip(&mut covers) {
                if input_covers(input, path) {
                    (*covers, covered) = (true, true);
                }
            }
            if covered {
                entries.push(Entry {
                    path: path.to_owned(),
                    ..e.clone()
                });
            }
        }
        let body = json!({"digest_version": INPUTS_VERSION, "kind": "inputs", "entries": entries});
        Ok(Inputs {
            digest: wrap(INPUTS_DOMAIN, &body),
            entries: entries.len(),
            empty: inputs
                .iter()
                .zip(covers)
                .filter(|(_, covers)| !covers)
                .map(|(input, _)| input.clone())
                .collect(),
        })
    }

    /// The verdict's limitations for what the checks could see but the
    /// digest does not hold.
    pub fn limitations(&self) -> Vec<String> {
        let s = &self.seen;
        [
            (
                &s.empty,
                "empty folders git doesn't track were present, so a checkout of these files has \
                 none",
            ),
            (
                &s.ignored,
                "judged in a work tree with ignored files present, which the checks could read \
                 but the artifact digest does not cover",
            ),
            (
                &s.special,
                "pipes, sockets or devices were present, which the artifact digest does not \
                 cover",
            ),
            (
                &s.unreadable,
                "folders or files could not be read, so the artifact digest does not cover them",
            ),
            (
                &s.unchecked,
                "submodules were not checked out, so the checks did not see their files",
            ),
            (
                &s.pointers,
                "Git LFS pointer files were present, so the checks saw the pointers, not the \
                 content they stand for",
            ),
            (
                &s.skipped_git,
                "nested repositories' .git folders were not hashed",
            ),
        ]
        .into_iter()
        .filter(|(paths, _)| !paths.is_empty())
        .map(|(paths, what)| {
            let mut paths = paths.clone();
            paths.sort();
            paths.dedup();
            format!("{what}: {}", listed(&paths))
        })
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

/// The digest of the files at `dir`: of its git work tree's top, leaving out
/// what git ignores, or (outside one, or with [`Source::Manifest`]) of `dir`
/// itself.
pub fn digest(dir: &Path, source: Source) -> Result<Artifact> {
    digest_with(dir, source, None, None)
}

/// [`digest`], not reading the files whose hashes the folder `cache` keeps
/// and whose status says they cannot have changed, and keeping there the
/// hashes of the files it reads (see [`crate::cache`]). The digest is the
/// same with any `cache`, or none.
///
/// In a work tree, the files `tracked` names are judged even when git
/// ignores them, as files in git's index are. Where git is not asked,
/// nothing is ignored and `tracked` changes nothing.
pub fn digest_with(
    dir: &Path,
    source: Source,
    cache: Option<&Path>,
    tracked: Option<&TrackedList>,
) -> Result<Artifact> {
    if source == Source::Manifest || !in_work_tree(dir) {
        return Walk::new(dir, None, cache, None)?.artifact(None);
    }
    let tools = Tools::for_files(dir)?;
    // What `root` just asked git for the same folder, if it did.
    let asked = ASKED.lock().unwrap_or_else(|e| e.into_inner()).take();
    let (top, commit) = match asked {
        Some((asked_dir, answer)) if asked_dir == dir => answer,
        _ => top_and_commit(dir)?,
    };
    let top = PathBuf::from(top);
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    if !(real(dir).starts_with(real(&top)) && top.join(".git").symlink_metadata().is_ok()) {
        return Err(Error::Usage(format!(
            "git takes the work tree of {} to be {}, which is not a folder holding it with its \
             .git (core.worktree or GIT_WORK_TREE points elsewhere), so the digest would not \
             describe these files. Judge a plain checkout.",
            dir.display(),
            top.display()
        )));
    }
    // The programs were told apart by the same root git works in.
    if real(&top) != real(tools.real_root()) {
        return Err(Error::Usage(format!(
            "git takes the work tree of {} to be {}, but its .git folders say {}, so the \
             programs outside the files could not be told apart. Remove the .git that git does \
             not use, then run again.",
            dir.display(),
            top.display(),
            tools.real_root().display()
        )));
    }
    // The project directory must be among the files: not ignored.
    let artifact = Walk::new(&top, Some(&tools), cache, tracked)?.artifact(commit)?;
    if let Ok(rel) = real(dir).strip_prefix(real(&top)) {
        let rel = rel.to_string_lossy().replace('\\', "/");
        let b = &artifact.binding;
        // The folder itself, or one it is in.
        let mut ignored = false;
        for p in rel
            .match_indices('/')
            .map(|(i, _)| &rel[..i])
            .chain([rel.as_str()])
            .filter(|p| !p.is_empty())
        {
            ignored |= b.skip.covers(&b.key(p)?);
        }
        if ignored {
            return Err(Error::Usage(format!(
                "{} is ignored by the git repository at {}, so no digest would cover it. Judge \
                 it from outside that repository, or stop ignoring it.",
                dir.display(),
                top.display()
            )));
        }
    }
    Ok(artifact)
}

/// The files under `dir` that differ on disk from when `before` was
/// digested: read from the disk alone, with git asked only whether new
/// paths are ignored, since the checks may have changed `.git`.
pub fn changed_since(before: &Artifact) -> Result<Vec<Change>> {
    before.binding.changes()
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
    /// An empty folder a check made: output, like an ignored file.
    EmptyFolder,
}

impl std::fmt::Display for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let how = match self.how {
            How::Created => "created",
            How::Changed => "changed",
            How::Deleted => "deleted",
            How::EmptyFolder => "an empty folder, created",
        };
        write!(f, "{} ({how})", self.path)
    }
}

/// `path`, from the judged root, as its path from the folder `prefix` there
/// (empty for the root itself), when it is under that folder.
fn from_folder<'p>(prefix: &str, path: &'p str) -> Option<&'p str> {
    if prefix.is_empty() {
        return Some(path);
    }
    path.strip_prefix(prefix)?.strip_prefix('/')
}

/// Whether `path` is the input `input` or under it: a folder covers what it
/// holds, never a name it only begins. An input may end in one `/`.
fn input_covers(input: &str, path: &str) -> bool {
    let input = input.strip_suffix('/').unwrap_or(input);
    path.strip_prefix(input)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn wrap(domain: &str, body: &Value) -> String {
    let canon = jcs::canonicalize(body).expect("digest bodies hold only strings and integers");
    let mut h = Context::new(&SHA256);
    h.update(domain.as_bytes());
    h.update(&[0]);
    h.update(canon.as_bytes());
    format!("sha256:{}", hex::encode(h.finish()))
}

/// The files of commit `rev` (whose tree is `tree`, from [`commit_tree`]) as
/// a fresh clone on this machine writes them, digested. The commit is
/// checked out in a repository of its own in a private folder, as a clone
/// makes one: `git init` gives it this machine's probes (case, links, modes)
/// and only the global and system config, so nothing of the repository's own
/// config, attributes outside its files or hooks plays a part. Its objects
/// are the repository's (alternates; for Git LFS, `lfs.storage`). Works in a
/// bare repository. A commit whose paths are the same file on this file
/// system (they differ only in case or normalization) is refused: no
/// checkout here holds all of its files.
pub fn at_commit(dir: &Path, tree: &str, rev: &str) -> Result<Artifact> {
    let path_of = |what: &str| {
        git_out(
            dir,
            &["rev-parse", "--path-format=absolute", "--git-path", what],
        )
    };
    let (objects, lfs) = (path_of("objects")?, path_of("lfs")?);
    // The export reads REPO's objects, so it has their format, whatever
    // this machine gives new repositories.
    let format = format!(
        "--object-format={}",
        git_out(dir, &["rev-parse", "--show-object-format"])?
    );
    let common = git_out(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let commit = git_out(
        dir,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .ok();
    // On the repository's own volume, so case and the like are the same as
    // for a clone beside it.
    const EXPORT: &str = "oss-verdict-export-";
    clear_stale(Path::new(&common), EXPORT);
    clear_stale(&std::env::temp_dir(), EXPORT);
    let tmp = crate::private_dir_in(Path::new(&common), EXPORT)
        .or_else(|_| crate::private_temp_dir(EXPORT))?;
    let _kept = Kept::new(tmp.path());
    let files = tmp.path().join("files");
    std::fs::create_dir(&files).map_err(|e| io_error(&files, &e))?;
    // git and the filters it runs come from outside the repository's work
    // tree (and so outside the export, which is in it or freshly made).
    let tools = Tools::for_files(dir)?;
    let failed = |e: Error| Error::Local(format!("exporting {rev} failed: {e}"));
    fresh_git(&tools, &files, &["init", "-q", "--template=", &format, "."]).map_err(failed)?;
    let alternates = files.join(".git/objects/info/alternates");
    std::fs::create_dir_all(alternates.parent().unwrap_or(&files))
        .and_then(|()| std::fs::write(&alternates, format!("{objects}\n")))
        .map_err(|e| failed(io_error(&alternates, &e)))?;
    fresh_git(&tools, &files, &["config", "lfs.storage", &lfs]).map_err(failed)?;
    if let Err(e) = fresh_git(&tools, &files, &["read-tree", "--reset", "-u", tree]) {
        return Err(partial_clone(dir, rev).unwrap_or_else(|| failed(e)));
    }
    // The walk comes first: it names a path that is not UTF-8, which the
    // listing below can't print.
    let mut artifact = Walk::new(&files, None, None, None)?
        .artifact(commit)
        .map_err(|e| match e {
            Error::Usage(m) => Error::Usage(format!("in commit {rev}, {m}")),
            e => e,
        })?;
    let listed = fresh_git(&tools, &files, &["ls-tree", "-r", "-z", tree])
        .map_err(failed)?
        .split('\0')
        .filter(|r| !r.is_empty() && !r.starts_with("160000 "))
        .count();
    let written = artifact.entries.iter().filter(|e| e.mode != FOLDER).count();
    if written < listed {
        return Err(Error::Usage(format!(
            "commit {rev} has paths that are the same file on this file system (they differ \
             only in case or Unicode normalization), so no checkout here holds all of its \
             files. Find its verdict on a file system that keeps them apart."
        )));
    }
    artifact.export = Some(std::sync::Arc::new(Export {
        _kept,
        _directory: tmp,
        files,
    }));
    Ok(artifact)
}

/// The refusal for `path` (shown lossily), whose name is not UTF-8 and is
/// not ignored: no manifest entry can name it, and leaving it out would let
/// files that differ in it share a digest.
fn not_utf8(path: &str) -> Error {
    Error::Usage(format!(
        "{path} (shown with U+FFFD) has a name that is not UTF-8, which the artifact digest \
         cannot name, so these files cannot be judged. Rename it, or git-ignore it."
    ))
}

/// For a partial clone (which lacks the blobs; nothing here fetches them),
/// the error that says so.
fn partial_clone(dir: &Path, rev: &str) -> Option<Error> {
    // Older git names the remote in `extensions.partialClone`; newer git
    // marks it `remote.<name>.promisor`.
    let old = git_out(dir, &["config", "--get", "extensions.partialClone"]);
    let promisor = || {
        let args = [
            "config",
            "--type=bool",
            "--get-regexp",
            r"^remote\..*\.promisor$",
        ];
        git_out(dir, &args).is_ok_and(|l| l.lines().any(|l| l.ends_with(" true")))
    };
    (old.is_ok_and(|f| !f.is_empty()) || promisor()).then(|| {
        Error::Usage(format!(
            "{} is a partial clone without the files of {rev}; fetch them (git -C {} fetch \
             origin {rev}) or use a full clone. Nothing was recorded.",
            dir.display(),
            dir.display()
        ))
    })
}

/// Remove the folders named `prefix…` in `parent` that are over an hour old:
/// exports a killed run could not clean up.
fn clear_stale(parent: &Path, prefix: &str) {
    let Ok(listing) = std::fs::read_dir(parent) else {
        return;
    };
    let hour = std::time::Duration::from_secs(3600);
    for entry in listing.flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(prefix)
            && entry.file_type().is_ok_and(|t| t.is_dir());
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > hour);
        if ours && old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// git in `at`, a repository of this module's own, with `tools`: none of
/// the variables that would point it at the user's repository.
fn fresh_git(tools: &Tools, at: &Path, args: &[&str]) -> Result<String> {
    let mut c = git_in(tools, at, args)?;
    for var in OUTER_REPO_VARS {
        c.env_remove(var);
    }
    let out = run(c, None).map_err(|e| spawn_error(at, args, e))?;
    finish(out, args).map(|s| s.trim().to_owned())
}

/// The tree of commit `rev` in the repository at `dir`, a work tree or a bare
/// repository. Git's own errors (no git, not a repository, an untrusted
/// owner) are reported as they are; only a name that is not a commit is
/// this error.
pub fn commit_tree(dir: &Path, rev: &str) -> Result<String> {
    git_out(dir, &["rev-parse", "--git-dir"])?;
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
    )
    .map_err(|_| {
        Error::Usage(format!(
            "{rev} is not a commit in the git repository at {}",
            dir.display()
        ))
    })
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
    let prefix = git_out(dir, &["rev-parse", "--show-prefix"])?;
    let path = path
        .to_str()
        .ok_or_else(|| Error::Usage(format!("{} is not a UTF-8 path", path.display())))?;
    let full = format!("{prefix}{}", path.trim_start_matches("./"));
    if git_out(
        dir,
        &["ls-tree", "--full-tree", "--name-only", tree, "--", &full],
    )?
    .is_empty()
    {
        return Err(Error::Usage(format!("commit {rev} has no {full}")));
    }
    let bytes = run_git(dir, &["cat-file", "blob", &format!("{tree}:{full}")])?;
    if !bytes.status.success() {
        if let Some(e) = partial_clone(dir, rev) {
            return Err(e);
        }
        return Err(Error::Local(format!(
            "git cat-file failed: {}",
            String::from_utf8_lossy(&bytes.stderr).trim()
        )));
    }
    String::from_utf8(bytes.stdout)
        .map_err(|_| Error::Usage(format!("{full} in commit {rev} is not UTF-8")))
}

/// Every contract file a commit's `tree` holds for the project at `dir`: the
/// standing contract and each change's, as `(path from the project folder,
/// text)`, read from git's objects, so the work tree is not touched. `rev`
/// names the commit in errors.
pub fn contracts_in_tree(dir: &Path, tree: &str, rev: &str) -> Result<Vec<(String, String)>> {
    contract_paths_in_tree(dir, tree)?
        .into_iter()
        .map(|path| {
            let text = file_in_tree(dir, tree, rev, Path::new(&path))?;
            Ok((path, text))
        })
        .collect()
}

pub fn contract_paths_in_tree(dir: &Path, tree: &str) -> Result<Vec<String>> {
    let prefix = git_out(dir, &["rev-parse", "--show-prefix"])?;
    let under = format!("{prefix}{}", crate::contract::ROOT);
    let old = format!("{prefix}{}", crate::contract::OLD_ROOT);
    let args = [
        "ls-tree",
        "-r",
        "-z",
        "--full-tree",
        "--name-only",
        tree,
        "--",
        &under,
        &old,
    ];
    let listed = finish(run_git(dir, &args)?, &args)?;
    Ok(listed
        .split('\0')
        .filter_map(|name| name.strip_prefix(prefix.as_str()))
        .filter(|path| crate::contract::is_contract_path(path))
        .map(str::to_owned)
        .collect())
}

/// The folder whose files make up the artifact: the top of the git work tree
/// holding `dir`, or `dir` itself.
pub fn root(dir: &Path) -> Result<PathBuf> {
    if in_work_tree(dir) {
        let answer = top_and_commit(dir)?;
        let top = PathBuf::from(&answer.0);
        *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some((dir.to_owned(), answer));
        return Ok(top);
    }
    Ok(dir.to_owned())
}

/// The top of a work tree and the commit checked out there, if any.
type TopAndCommit = (String, Option<String>);

/// What [`root`] last learned from git, and for which folder, for the
/// [`digest_with`] that follows it to take: git starts once for both.
static ASKED: Mutex<Option<(PathBuf, TopAndCommit)>> = Mutex::new(None);

/// The top of the work tree holding `dir`, and the commit checked out there
/// (none before the first commit), from one git: it prints the top, then
/// HEAD's commit, or fails there when HEAD names none.
fn top_and_commit(dir: &Path) -> Result<TopAndCommit> {
    top_and_commit_of(run_git(dir, &TOP_AND_COMMIT)?)
}

const TOP_AND_COMMIT: [&str; 5] = [
    "rev-parse",
    "--show-toplevel",
    "--verify",
    "--quiet",
    "HEAD",
];

/// [`top_and_commit`], from what its git printed.
fn top_and_commit_of(out: Output) -> Result<TopAndCommit> {
    if out.stdout.is_empty() {
        // Not a work tree git can use: its own words.
        return finish(out, &TOP_AND_COMMIT).map(|top| (top, None));
    }
    let head = out.status.success();
    let text = utf8(out.stdout, &TOP_AND_COMMIT)?;
    let text = text.trim();
    Ok(match text.rsplit_once('\n').filter(|_| head) {
        Some((top, commit)) => (top.trim().to_owned(), Some(commit.to_owned())),
        None => (text.to_owned(), None),
    })
}

/// A git work tree: `GIT_DIR` is set, or `dir` or an ancestor has a `.git`
/// that is a repository (see [`crate::tools::repository_top`]).
pub(crate) fn in_work_tree(dir: &Path) -> bool {
    std::env::var_os("GIT_DIR").is_some()
        || crate::tools::repository_top(&dir.canonicalize().unwrap_or_else(|_| dir.to_owned()))
            .is_some()
}

/// The oldest git this module works with.
const GIT_FLOOR: (u32, u32) = (2, 31);

/// Whether the git at `exe` is [`GIT_FLOOR`] or later. A git found new
/// enough is not asked again.
fn check_version(exe: &Path) -> Result<()> {
    static NEW_ENOUGH: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let known = || NEW_ENOUGH.lock().unwrap_or_else(|e| e.into_inner());
    if known().contains(exe) {
        return Ok(());
    }
    let out = Command::new(exe)
        .arg("--version")
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| Error::Local(format!("running {} --version: {e}", exe.display())))?;
    if !out.status.success() {
        return Err(Error::Local(format!(
            "git --version failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let version = text.trim().strip_prefix("git version ").unwrap_or("");
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(major), Some(minor)) if (major, minor) >= GIT_FLOOR => {
            known().insert(exe.to_owned());
            Ok(())
        }
        _ => Err(Error::Local(format!(
            "this needs git {}.{} or later, but {} says {:?}; install a newer git",
            GIT_FLOOR.0,
            GIT_FLOOR.1,
            exe.display(),
            text.trim()
        ))),
    }
}

/// git in `dir` with [`GIT_SETTINGS`]. It and the programs it runs come
/// from outside the files at `dir` (see [`Tools`]).
fn git(dir: &Path, args: &[&str]) -> Result<Command> {
    git_in(&Tools::for_files(dir)?, dir, args)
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
    check_version(&exe)?;
    let no_hooks = std::env::current_exe()
        .map_err(|e| Error::Local(format!("finding this program, to keep git hooks off: {e}")))?;
    let mut c = Command::new(exe);
    c.current_dir(dir).env("PATH", tools.path()).envs(GIT_ENV);
    for s in GIT_SETTINGS {
        c.args(["-c", s]);
    }
    c.arg("-c")
        .arg(format!("core.hooksPath={}", no_hooks.display()));
    c.args(args);
    Ok(c)
}

/// Run [`git`] to the end.
pub(crate) fn run_git(dir: &Path, args: &[&str]) -> Result<Output> {
    run(git(dir, args)?, None).map_err(|e| spawn_error(dir, args, e))
}

pub(crate) fn git_out(dir: &Path, args: &[&str]) -> Result<String> {
    finish(run_git(dir, args)?, args).map(|s| s.trim().to_owned())
}

/// git processes running now, and the private export folders in use, so a
/// stop signal can end them and leave nothing behind.
static RUNNING: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());
static EXPORTS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Kill every git this module is running and remove its private export
/// folders. For signal handlers and the panic hook.
pub fn stop_all() {
    let running = std::mem::take(&mut *RUNNING.lock().unwrap_or_else(|e| e.into_inner()));
    for pid in running {
        kill(pid);
    }
    let exports = std::mem::take(&mut *EXPORTS.lock().unwrap_or_else(|e| e.into_inner()));
    for dir in exports {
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
pub(crate) fn finish(out: Output, args: &[&str]) -> Result<String> {
    if !out.status.success() {
        return Err(Error::Local(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    utf8(out.stdout, args)
}

/// What git printed, as text.
fn utf8(stdout: Vec<u8>, args: &[&str]) -> Result<String> {
    String::from_utf8(stdout).map_err(|_| {
        Error::Local(format!(
            "git {} printed something that is not UTF-8",
            args.first().copied().unwrap_or("")
        ))
    })
}

/// How a repository's git spells a path, so its output can be matched to
/// the names on disk: case-folded where the file system ignores case, and
/// composed where git composes names (`core.precomposeUnicode`, on macOS).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Keys {
    fold: bool,
    /// Learned at the first name that is not ASCII: composing changes no
    /// other, so most repositories never start a git to ask.
    precompose: OnceLock<bool>,
}

impl Keys {
    /// The key of `path`; `ask` says whether git composes names, if a name
    /// that is not ASCII needs to know and none has asked yet.
    fn key(&self, path: &str, ask: impl FnOnce() -> Result<bool>) -> Result<String> {
        use unicode_normalization::UnicodeNormalization;
        let precompose = !path.is_ascii()
            && match self.precompose.get() {
                Some(known) => *known,
                None => {
                    let asked = ask()?;
                    *self.precompose.get_or_init(|| asked)
                }
            };
        let path: String = if precompose {
            path.nfc().collect()
        } else {
            path.to_owned()
        };
        Ok(if self.fold { path.to_lowercase() } else { path })
    }
}

/// Whether the git of the repository at `root` composes names
/// (`core.precomposeUnicode`, on macOS); never without git.
fn precomposes(tools: Option<&Tools>, root: &Path, fold: bool) -> Result<bool> {
    let Some(tools) = tools.filter(|_| cfg!(target_os = "macos")) else {
        return Ok(false);
    };
    let args = ["config", "--type=bool", "--get", "core.precomposeUnicode"];
    Ok(repo_git(tools, root, "", fold, &args, None, &[0, 1])?.trim() == "true")
}

/// Paths git ignores, each with everything under it, by [`Keys::key`]. A
/// walk meets a folder before what is in it, so each path is one lookup.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Skip(HashSet<String>);

impl Skip {
    fn covers(&self, key: &str) -> bool {
        self.0.contains(key)
    }
}

/// The files a [`TrackedList`] names, by [`Keys::key`], and the folders
/// above them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Named {
    files: HashSet<String>,
    above: HashSet<String>,
}

/// The files to hash, and what is left out, found by walking the judged
/// root. With `tools`, each repository's git says what it ignores.
struct Walk<'t> {
    root: PathBuf,
    tools: Option<&'t Tools>,
    /// The folder that keeps file hashes between runs, if one may be used.
    cache: Option<&'t Path>,
    keys: Keys,
    skip: Skip,
    /// The listed files, which are judged even when git ignores them.
    named: Named,
    /// What git ignores but is not left out, by key: the listed files, and
    /// the folders looked into for them.
    unignored: HashSet<String>,
    /// Left out by path: the repositories' `.git` folders.
    gits: BTreeSet<String>,
    /// Nested repositories, by path.
    nested: BTreeSet<String>,
    files: Vec<String>,
    empty: Vec<String>,
    seen: Seen,
}

impl<'t> Walk<'t> {
    fn new(
        root: &Path,
        tools: Option<&'t Tools>,
        cache: Option<&'t Path>,
        tracked: Option<&TrackedList>,
    ) -> Result<Self> {
        let mut walk = Self {
            root: root.to_owned(),
            tools,
            cache,
            keys: Keys::default(),
            skip: Skip::default(),
            named: Named::default(),
            unignored: HashSet::new(),
            gits: BTreeSet::new(),
            nested: BTreeSet::new(),
            files: Vec::new(),
            empty: Vec::new(),
            seen: Seen::default(),
        };
        if tools.is_some() {
            walk.keys.fold = case_insensitive(root);
            walk.enter_repo("")?;
            for path in tracked.iter().flat_map(|t| &t.paths) {
                let key = walk.key(path)?;
                let folders = key.match_indices('/').map(|(i, _)| key[..i].to_owned());
                walk.named.above.extend(folders);
                walk.named.files.insert(key);
            }
        }
        Ok(walk)
    }

    /// How git spells `path` (see [`Keys`]).
    fn key(&self, path: &str) -> Result<String> {
        self.keys
            .key(path, || precomposes(self.tools, &self.root, self.keys.fold))
    }

    /// git in the repository at `rel` (from the root), as [`git_in`] runs
    /// it, with case as the file system has it; a nested one's git does not
    /// keep the variables naming the outer repository. An exit in `ok`
    /// counts as success.
    fn git_in_repo(&self, rel: &str, args: &[&str], ok: &[i32]) -> Result<String> {
        repo_git(
            self.tools.expect("git is used with tools"),
            &self.root,
            rel,
            self.keys.fold,
            args,
            None,
            ok,
        )
    }

    /// Note what the repository at `rel` ignores, and its submodules that
    /// are not checked out.
    fn enter_repo(&mut self, rel: &str) -> Result<()> {
        let prefix = if rel.is_empty() {
            String::new()
        } else {
            format!("{rel}/")
        };
        let args = [
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ];
        for path in self
            .git_in_repo(rel, &args, &[0])?
            .split('\0')
            .filter(|p| !p.is_empty())
        {
            let full = format!("{prefix}{path}");
            let key = self.key(full.trim_end_matches('/'))?;
            self.skip.0.insert(key);
            self.seen.ignored.push(full);
        }
        let top = self.root.join(rel);
        if top.join(".gitmodules").is_file() {
            let args = [
                "config",
                "-z",
                "--file",
                ".gitmodules",
                "--get-regexp",
                r"^submodule\..*\.path$",
            ];
            let listed = self.git_in_repo(rel, &args, &[0, 1])?;
            let paths: Vec<&str> = listed
                .split('\0')
                .filter_map(|e| e.split_once('\n').map(|(_, p)| p))
                .filter(|p| {
                    let folder = top.join(p);
                    Path::new(p)
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
                        && folder.is_dir()
                        && folder.join(".git").symlink_metadata().is_err()
                })
                .collect();
            if !paths.is_empty() {
                // A submodule only where the index has one, or the folder
                // is empty (not a stale entry over tracked files). `./`, so
                // a path is that path, not pathspec magic.
                let literal: Vec<String> = paths.iter().map(|p| format!("./{p}")).collect();
                let mut args = vec!["ls-files", "-s", "-z", "--"];
                args.extend(literal.iter().map(String::as_str));
                let staged = self.git_in_repo(rel, &args, &[0])?;
                for path in paths {
                    let gitlink = staged
                        .split('\0')
                        .any(|r| r.starts_with("160000 ") && r.ends_with(&format!("\t{path}")));
                    let empty = std::fs::read_dir(top.join(path))
                        .map(|mut l| l.next().is_none())
                        .unwrap_or(false);
                    if gitlink || empty {
                        self.seen.unchecked.push(format!("{prefix}{path}"));
                    }
                }
            }
        }
        Ok(())
    }

    /// Walk the folder at `rel` (from the root).
    fn dir(&mut self, rel: &str) -> Result<()> {
        let dir = self.root.join(rel);
        let listing = match std::fs::read_dir(&dir) {
            Ok(l) => l,
            Err(e) if !rel.is_empty() && e.kind() == std::io::ErrorKind::PermissionDenied => {
                self.seen.unreadable.push(rel.to_owned());
                return Ok(());
            }
            Err(e) => return Err(io_error(&dir, &e)),
        };
        let repo_top = (rel.is_empty() && self.tools.is_some()) || self.nested.contains(rel);
        let mut any = false;
        for entry in listing {
            any = true;
            let entry = entry.map_err(|e| io_error(&dir, &e))?;
            let path = entry.path();
            let os_name = entry.file_name();
            // Shown with U+FFFD where it is not UTF-8, as git's output is read.
            let name = os_name.to_string_lossy();
            let child = if rel.is_empty() {
                name.to_string()
            } else {
                format!("{rel}/{name}")
            };
            if name == ".git" && (repo_top || crate::tools::is_repository(&path)) {
                if self.tools.is_none() && !rel.is_empty() {
                    self.seen.skipped_git.push(child.clone());
                }
                self.gits.insert(child);
                continue;
            }
            let key = self.key(&child)?;
            if self.skip.covers(&key) {
                if !self.named.files.contains(&key) && !self.named.above.contains(&key) {
                    continue;
                }
                // Ignored, but a listed file is judged as a tracked one is,
                // and a folder that may hold one is looked into for it.
                let ft = entry.file_type().map_err(|e| io_error(&path, &e))?;
                if ft.is_dir() && self.named.above.contains(&key) {
                    self.unignore(&key);
                    self.ignored_dir(&child)?;
                    continue;
                }
                if !(self.named.files.contains(&key) && (ft.is_file() || ft.is_symlink())) {
                    continue;
                }
                self.unignore(&key);
            }
            if os_name.to_str().is_none() {
                // No manifest path can hold it, and leaving it out would let
                // files that differ in it share a digest.
                return Err(not_utf8(&child));
            }
            let ft = entry.file_type().map_err(|e| io_error(&path, &e))?;
            if ft.is_dir() {
                if self.tools.is_some() && crate::tools::is_repository(&path.join(".git")) {
                    self.nested.insert(child.clone());
                    self.enter_repo(&child)?;
                }
                self.dir(&child)?;
            } else if ft.is_file() || ft.is_symlink() {
                self.files.push(child);
            } else {
                self.seen.special.push(child);
            }
        }
        if !any && !rel.is_empty() {
            self.empty.push(rel.to_owned());
        }
        Ok(())
    }

    /// No longer leave out the path of `key`, which git ignores.
    fn unignore(&mut self, key: &str) {
        self.skip.0.remove(key);
        self.unignored.insert(key.to_owned());
    }

    /// Walk the folder at `rel`, which git ignores and which may hold listed
    /// files: those are judged, and everything else in it is ignored, as
    /// git says of an ignored folder that holds tracked files. A repository
    /// in it is not asked: nothing but the listed files is judged here.
    fn ignored_dir(&mut self, rel: &str) -> Result<()> {
        let dir = self.root.join(rel);
        let listing = match std::fs::read_dir(&dir) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                self.seen.unreadable.push(rel.to_owned());
                return Ok(());
            }
            Err(e) => return Err(io_error(&dir, &e)),
        };
        for entry in listing {
            let entry = entry.map_err(|e| io_error(&dir, &e))?;
            let path = entry.path();
            let os_name = entry.file_name();
            let name = os_name.to_string_lossy();
            let child = format!("{rel}/{name}");
            if name == ".git" && crate::tools::is_repository(&path) {
                self.gits.insert(child);
                continue;
            }
            let key = self.key(&child)?;
            let ft = entry.file_type().map_err(|e| io_error(&path, &e))?;
            // A listed name is UTF-8, and so is the file it names.
            let utf8 = os_name.to_str().is_some();
            if utf8 && ft.is_dir() && self.named.above.contains(&key) {
                self.unignore(&key);
                self.ignored_dir(&child)?;
            } else if utf8 && (ft.is_file() || ft.is_symlink()) && self.named.files.contains(&key) {
                self.unignore(&key);
                self.files.push(child);
            } else if self.skip.0.insert(key) {
                // Not one git named itself, as it does in a folder whose
                // every file it ignores.
                let folder = if ft.is_dir() { "/" } else { "" };
                self.seen.ignored.push(format!("{child}{folder}"));
            }
        }
        Ok(())
    }

    /// Walk, hash every file on the machine's threads (but those whose kept
    /// hash still stands), and make the digest.
    fn artifact(mut self, commit: Option<String>) -> Result<Artifact> {
        self.dir("")?;
        if !self.unignored.is_empty() {
            // Not ignored after all: the listed files, and the folders
            // looked into for them, whose other files are named instead.
            let mut ignored = Vec::new();
            for path in std::mem::take(&mut self.seen.ignored) {
                let key = self.key(path.trim_end_matches('/'))?;
                if !self.unignored.contains(&key) {
                    ignored.push(path);
                }
            }
            self.seen.ignored = ignored;
        }
        let root = self.root.clone();
        // Before any file's status is read: a status vouches for bytes only
        // when its times are safely older than this.
        let started = cache::now();
        let kept = self.cache.and_then(|folder| Hashes::open(folder, &root));
        let found = in_parallel(&self.files, |rel| {
            read_entry(&root.join(rel), rel, started, kept.as_ref())
        });
        let mut entries = Vec::with_capacity(self.files.len() + self.empty.len());
        let mut left = self.gits;
        let mut stamps = HashMap::new();
        // How many kept hashes stood in for a read.
        let mut spared = 0;
        for (rel, found) in self.files.into_iter().zip(found) {
            match found? {
                Found::Entry(e, read) => {
                    if read.pointer {
                        self.seen.pointers.push(rel.clone());
                    }
                    if let Some(stamp) = read.stamp {
                        stamps.insert(rel, (stamp, read.pointer));
                    }
                    spared += usize::from(read.spared);
                    entries.push(e);
                }
                Found::Special => {
                    self.seen.special.push(rel.clone());
                    left.insert(rel);
                }
                Found::Unreadable => {
                    self.seen.unreadable.push(rel.clone());
                    left.insert(rel);
                }
            }
        }
        left.extend(self.seen.special.iter().cloned());
        left.extend(self.seen.unreadable.iter().cloned());
        // Each ignored folder once, not what it holds as well (a venv's own
        // .gitignore ignores it all, so git lists both).
        let ignored = std::mem::take(&mut self.seen.ignored);
        let folders: BTreeSet<&str> = ignored
            .iter()
            .filter(|p| p.ends_with('/'))
            .map(String::as_str)
            .collect();
        let inside = |p: &str| {
            p.match_indices('/')
                .any(|(i, _)| i + 1 < p.len() && folders.contains(&p[..=i]))
        };
        self.seen.ignored = ignored.iter().filter(|p| !inside(p)).cloned().collect();
        // Named, but for a submodule's folder, which a checkout has too.
        let unchecked = &self.seen.unchecked;
        self.seen.empty = self
            .empty
            .iter()
            .filter(|p| !unchecked.contains(p))
            .cloned()
            .collect();
        entries.extend(self.empty.into_iter().map(|path| Entry {
            path,
            mode: FOLDER,
            sha256: None,
        }));
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        // Written unless it would be the same: every kept hash stood, and
        // there is none to add.
        if let Some(kept) = kept.filter(|k| spared != k.len() || spared != stamps.len()) {
            let hashes: Vec<(&str, Hashed)> = entries
                .iter()
                .filter_map(|e| {
                    let (stamp, pointer) = *stamps.get(&e.path)?;
                    let sha256 = hex::decode(e.sha256.as_deref()?).ok()?.try_into().ok()?;
                    let hashed = Hashed {
                        stamp,
                        sha256,
                        pointer,
                    };
                    Some((e.path.as_str(), hashed))
                })
                .collect();
            kept.save(started, &hashes);
        }
        let body =
            json!({"digest_version": DIGEST_VERSION, "kind": "manifest", "entries": entries});
        let binding = Binding {
            root: self.root,
            entries: entries
                .iter()
                .map(|e| (e.path.clone(), e.clone()))
                .collect(),
            stamps: stamps
                .into_iter()
                .filter(|(_, (stamp, _))| stamp.settled(started))
                .map(|(path, (stamp, _))| (path, stamp))
                .collect(),
            skip: self.skip,
            named: self.named,
            left,
            nested: self.nested,
            git: self.tools.is_some(),
            keys: self.keys,
        };
        Ok(Artifact {
            digest: wrap(DOMAIN, &body),
            entries,
            seen: self.seen,
            binding,
            commit,
            export: None,
        })
    }
}

/// git in the repository at `rel` under `root`, with case as the file
/// system has it, from `input` if given; an exit in `ok` counts as success.
fn repo_git(
    tools: &Tools,
    root: &Path,
    rel: &str,
    fold: bool,
    args: &[&str],
    input: Option<&[u8]>,
    ok: &[i32],
) -> Result<String> {
    let top = root.join(rel);
    let case = format!("core.ignoreCase={fold}");
    let all: Vec<&str> = ["-c", case.as_str()]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    let mut c = git_in(tools, &top, &all)?;
    if !rel.is_empty() {
        for var in OUTER_REPO_VARS {
            c.env_remove(var);
        }
    }
    let out = run(c, input).map_err(|e| spawn_error(&top, args, e))?;
    match out.status.code() {
        Some(code) if code != 0 && ok.contains(&code) => Ok(String::new()),
        // Paths that are not UTF-8 read as the walk reads them.
        Some(0) => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        _ => finish(out, args),
    }
}

/// A walked path, read.
enum Found {
    Entry(Entry, Read),
    /// Not a file or link any more.
    Special,
    Unreadable,
}

/// What was learned of a file beside its entry.
#[derive(Default)]
struct Read {
    /// Whether it is a Git LFS pointer file.
    pointer: bool,
    /// The status of the file whose bytes were hashed, the same before and
    /// after the reading. Where its times are safely older than the reading
    /// ([`Stamp::settled`]), the file need not be read again until it
    /// differs.
    stamp: Option<Stamp>,
    /// Whether a kept hash stood in for reading it.
    spared: bool,
}

/// The file or link at `path` (named `rel`), read once, or not at all when
/// `kept` has its hash and its status says it cannot have changed. `started`
/// is when this reading of the files began (see [`Stamp::settled`]).
fn read_entry(path: &Path, rel: &str, started: i128, kept: Option<&Hashes>) -> Result<Found> {
    let denied = |e: &std::io::Error| e.kind() == std::io::ErrorKind::PermissionDenied;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if denied(&e) => return Ok(Found::Unreadable),
        Err(e) => return Err(io_error(path, &e)),
    };
    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = std::fs::read_link(path).map_err(|e| io_error(path, &e))?;
        #[cfg(unix)]
        let bytes = std::os::unix::ffi::OsStrExt::as_bytes(target.as_os_str()).to_vec();
        #[cfg(not(unix))]
        let bytes = target.to_string_lossy().replace('\\', "/").into_bytes();
        let e = Entry {
            path: rel.to_owned(),
            mode: "120000",
            sha256: Some(hex::encode(ring::digest::digest(&SHA256, &bytes))),
        };
        return Ok(Found::Entry(e, Read::default()));
    }
    if !ft.is_file() {
        return Ok(Found::Special);
    }
    let stamp = Stamp::of(&meta);
    if let Some((stamp, hashed)) = stamp.and_then(|s| Some((s, kept?.get(rel, &s, started)?))) {
        let e = Entry {
            path: rel.to_owned(),
            mode: file_mode(&meta),
            sha256: Some(hex::encode(hashed.sha256)),
        };
        let read = Read {
            pointer: hashed.pointer,
            stamp: Some(stamp),
            spared: true,
        };
        return Ok(Found::Entry(e, read));
    }
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if denied(&e) => return Ok(Found::Unreadable),
        Err(e) => return Err(io_error(path, &e)),
    };
    let (mut h, mut head) = (Context::new(&SHA256), Vec::new());
    let mut buf = [0u8; 16 * 1024];
    let mut total = 0u64;
    loop {
        let n = match std::io::Read::read(&mut file, &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(io_error(path, &e)),
        };
        h.update(&buf[..n]);
        total += n as u64;
        if total < LFS_POINTER_MAX {
            head.extend_from_slice(&buf[..n]);
        }
    }
    let pointer = total < LFS_POINTER_MAX && is_lfs_pointer(&head);
    let e = Entry {
        path: rel.to_owned(),
        mode: file_mode(&meta),
        sha256: Some(hex::encode(h.finish())),
    };
    // The status is of these bytes if the file read is the one it describes,
    // unchanged while it was read.
    let after = file.metadata().ok().and_then(|m| Stamp::of(&m));
    let stamp = stamp.filter(|s| after == Some(*s));
    let read = Read {
        pointer,
        stamp,
        spared: false,
    };
    Ok(Found::Entry(e, read))
}

/// Whether `bytes` are a Git LFS pointer, whole, as git-lfs writes one.
fn is_lfs_pointer(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let fields = text
        .strip_prefix("version https://git-lfs.github.com/spec/v1\noid sha256:")
        .and_then(|rest| rest.strip_suffix('\n'))
        .and_then(|rest| rest.split_once("\nsize "));
    let Some((oid, size)) = fields else {
        return false;
    };
    oid.len() == 64
        && oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && !size.is_empty()
        && size.bytes().all(|b| b.is_ascii_digit())
}

/// What the files were when digested, to compare the disk with after the
/// checks without asking git about them again.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Binding {
    root: PathBuf,
    entries: BTreeMap<String, Entry>,
    /// The status of each file whose times were safely older than its
    /// reading: while it is the same, the file has not changed.
    stamps: HashMap<String, Stamp>,
    skip: Skip,
    /// The listed files: judged when they appear, even where git ignores
    /// them.
    named: Named,
    /// Left out by path: `.git` folders, and what could not be hashed.
    left: BTreeSet<String>,
    nested: BTreeSet<String>,
    /// Whether git said what is ignored, and so may say it of new paths.
    git: bool,
    keys: Keys,
}

impl Binding {
    /// How git spells `path` (see [`Keys`]).
    fn key(&self, path: &str) -> Result<String> {
        self.keys.key(path, || {
            let tools = match self.git {
                true => Some(Tools::for_files(&self.root)?),
                false => None,
            };
            precomposes(tools.as_ref(), &self.root, self.keys.fold)
        })
    }

    /// What differs on disk from this record: entries changed or deleted,
    /// and new paths git does not ignore. A file is read only if its status
    /// is not the one that vouched for its bytes.
    fn changes(&self) -> Result<Vec<Change>> {
        // Folders that held recorded entries: walked, not new.
        let held: BTreeSet<&str> = self
            .entries
            .keys()
            .flat_map(|p| {
                p.match_indices('/')
                    .map(move |(i, _)| &p[..i])
                    .chain([p.as_str()])
            })
            .chain(self.nested.iter().map(String::as_str))
            .collect();
        let mut again = Rewalk {
            b: self,
            held: &held,
            found: BTreeSet::new(),
            reads: Vec::new(),
            changes: Vec::new(),
            new: Vec::new(),
            raw: BTreeMap::new(),
            new_folders: BTreeSet::new(),
        };
        let mut dirs = vec![String::new()];
        // New folders are looked into only when git does not ignore them.
        while !dirs.is_empty() {
            for dir in std::mem::take(&mut dirs) {
                again.dir(&dir)?;
            }
            let new = std::mem::take(&mut again.new);
            let (new, holding) = self.not_ignored(new, &again.raw)?;
            // Ignored folders that may hold listed files are looked into
            // for those alone.
            dirs.extend(holding);
            for (path, folder) in new {
                if again.raw.contains_key(&path) {
                    return Err(not_utf8(&path));
                }
                if folder {
                    again.new_folders.insert(path.clone());
                    dirs.push(path);
                } else {
                    again.changes.push(Change {
                        path,
                        how: How::Created,
                    });
                }
            }
        }
        let Rewalk {
            found,
            reads,
            mut changes,
            ..
        } = again;
        let same = in_parallel(&reads, |rel| -> Result<bool> {
            let path = self.root.join(rel);
            let status = || Stamp::of(&std::fs::symlink_metadata(&path).ok()?);
            if self
                .stamps
                .get(rel)
                .is_some_and(|was| status() == Some(*was))
            {
                return Ok(true);
            }
            let now = read_entry(&path, rel, i128::MIN, None)?;
            Ok(matches!(now, Found::Entry(e, _) if Some(&e) == self.entries.get(rel)))
        });
        for (rel, same) in reads.into_iter().zip(same) {
            if !same? {
                changes.push(Change {
                    path: rel,
                    how: How::Changed,
                });
            }
        }
        changes.extend(
            self.entries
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
    /// asked of the repository each is in, and the listed files among those
    /// it does; then the folders it ignores that may hold listed files.
    /// Which files git tracks does not matter: these were not on disk
    /// before.
    fn not_ignored(
        &self,
        paths: Vec<(String, bool)>,
        raw: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Unignored> {
        if paths.is_empty() || !self.git {
            return Ok((paths, Vec::new()));
        }
        let tools = Tools::for_files(&self.root)?;
        // From the repository holding it: its bytes, which git echoes (and
        // which read back as the shown path).
        let mut by_repo: BTreeMap<&str, Vec<&[u8]>> = BTreeMap::new();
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
            // The repository's part is UTF-8, so the same bytes in both.
            let bytes = raw.get(path).map_or(path.as_bytes(), Vec::as_slice);
            let inside = &bytes[repo.len()..];
            by_repo
                .entry(repo)
                .or_default()
                .push(inside.strip_prefix(b"/").unwrap_or(inside));
        }
        let mut ignored = BTreeSet::new();
        for (repo, inside) in by_repo {
            // `./`, so a name like `:(glob)x` is that file, not pathspec magic.
            let input: Vec<u8> = inside
                .iter()
                .flat_map(|p| [b"./", *p, b"\0"].concat())
                .collect();
            let args = ["check-ignore", "--no-index", "-z", "--stdin"];
            // 1: none of them is ignored.
            let text = repo_git(
                &tools,
                &self.root,
                repo,
                self.keys.fold,
                &args,
                Some(&input),
                &[1],
            )?;
            let prefix = if repo.is_empty() {
                String::new()
            } else {
                format!("{repo}/")
            };
            ignored.extend(
                text.split('\0')
                    .filter(|p| !p.is_empty())
                    .map(|p| format!("{prefix}{}", p.strip_prefix("./").unwrap_or(p))),
            );
        }
        let (mut kept, mut holding) = (Vec::new(), Vec::new());
        for (path, folder) in paths {
            if !ignored.contains(&path) {
                kept.push((path, folder));
            } else if !raw.contains_key(&path) {
                let key = self.key(&path)?;
                if folder && self.named.above.contains(&key) {
                    holding.push(path);
                } else if !folder && self.named.files.contains(&key) {
                    kept.push((path, false));
                }
            }
        }
        Ok((kept, holding))
    }
}

/// Of new paths: those git does not ignore or the list names (each marked
/// if a folder), and the ignored folders that may hold listed files.
type Unignored = (Vec<(String, bool)>, Vec<String>);

/// The disk side of [`Binding::changes`].
struct Rewalk<'r> {
    b: &'r Binding,
    held: &'r BTreeSet<&'r str>,
    /// Recorded entries still on disk.
    found: BTreeSet<String>,
    /// Recorded files and links to read again.
    reads: Vec<String>,
    changes: Vec<Change>,
    /// Paths not in the record, each marked if a folder.
    new: Vec<(String, bool)>,
    /// The bytes of new paths whose names are not UTF-8, by shown path.
    raw: BTreeMap<String, Vec<u8>>,
    /// New folders git does not ignore: one left empty is new too.
    new_folders: BTreeSet<String>,
}

impl Rewalk<'_> {
    fn dir(&mut self, rel: &str) -> Result<()> {
        let dir = self.b.root.join(rel);
        let listing = std::fs::read_dir(&dir).map_err(|e| io_error(&dir, &e))?;
        let mut any = false;
        for entry in listing {
            any = true;
            let entry = entry.map_err(|e| io_error(&dir, &e))?;
            let os_name = entry.file_name();
            let name = os_name.to_string_lossy();
            let child = if rel.is_empty() {
                name.to_string()
            } else {
                format!("{rel}/{name}")
            };
            if self.b.left.contains(&child) || self.b.skip.covers(&self.b.key(&child)?) {
                continue;
            }
            if os_name.to_str().is_none() {
                // New, whatever its shown name looks like: refused unless git
                // ignores it, asked by its own bytes (`rel` is UTF-8, as only
                // such folders are walked).
                let mut raw = rel.as_bytes().to_vec();
                if !rel.is_empty() {
                    raw.push(b'/');
                }
                raw.extend_from_slice(os_name.as_encoded_bytes());
                self.raw.insert(child.clone(), raw);
                self.new.push((child, false));
                continue;
            }
            let ft = entry.file_type().map_err(|e| io_error(&entry.path(), &e))?;
            let was = self.b.entries.get(&child);
            if ft.is_dir() && was.is_some_and(|e| e.mode != FOLDER) {
                // A file or link that is now a folder.
                self.found.insert(child.clone());
                self.changes.push(Change {
                    path: child,
                    how: How::Changed,
                });
            } else if ft.is_dir() {
                if self.held.contains(child.as_str()) {
                    self.dir(&child)?;
                } else {
                    // A new repository's .git is named, not looked into.
                    let folder = name != ".git";
                    self.new.push((child, folder));
                }
            } else if self.b.entries.contains_key(&child) {
                self.found.insert(child.clone());
                self.reads.push(child);
            } else if ft.is_file() || ft.is_symlink() {
                self.new.push((child, false));
            }
        }
        // A recorded empty folder is still there, but anything in it, even
        // an ignored name, changes it, as in the digest.
        if self.b.entries.get(rel).is_some_and(|e| e.mode == FOLDER) {
            self.found.insert(rel.to_owned());
            if any {
                self.changes.push(Change {
                    path: rel.to_owned(),
                    how: How::Changed,
                });
            }
        }
        if !any && self.new_folders.contains(rel) {
            self.changes.push(Change {
                path: format!("{rel}/"),
                how: How::EmptyFolder,
            });
        }
        Ok(())
    }
}

/// A private folder in use, removed by [`stop_all`] until dropped.
#[derive(Debug)]
struct Kept(PathBuf);

impl Kept {
    fn new(dir: &Path) -> Self {
        EXPORTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(dir.to_owned());
        Self(dir.to_owned())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        EXPORTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// Whether the file system holding the repository at `top` ignores case:
/// `.GIT` is its `.git` (on Unix, the same file, so a `.GIT` folder planted
/// beside it on a file system that keeps case does not count).
fn case_insensitive(top: &Path) -> bool {
    let (Ok(lower), Ok(upper)) = (
        std::fs::symlink_metadata(top.join(".git")),
        std::fs::symlink_metadata(top.join(".GIT")),
    ) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        lower.dev() == upper.dev() && lower.ino() == upper.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = (lower, upper);
        true
    }
}

/// `f` of each of `items`, in order, on up to 4 threads. More only contend
/// for the file system: reading 30,000 small files on a 16-core Mac took as
/// long on 2 to 4 threads, and twice as long on 8.
fn in_parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    if threads < 2 || items.len() < 64 {
        return items.iter().map(f).collect();
    }
    let next = AtomicUsize::new(0);
    let parts: Vec<Vec<(usize, R)>> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(i) else {
                            return done;
                        };
                        done.push((i, f(item)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    let mut out: Vec<Option<R>> = std::iter::repeat_with(|| None).take(items.len()).collect();
    for (i, r) in parts.into_iter().flatten() {
        out[i] = Some(r);
    }
    out.into_iter()
        .map(|r| r.expect("every item was done"))
        .collect()
}

/// `e`, met reading `path`, in plain words (without the system's code).
fn io_error(path: &Path, e: &std::io::Error) -> Error {
    let text = e.to_string();
    let words = text.split(" (os error").next().unwrap_or(&text);
    Error::Local(format!("{}: {}", path.display(), words.to_lowercase()))
}

/// A file's mode as git records it: executable when its owner may run it.
#[cfg(unix)]
fn file_mode(meta: &std::fs::Metadata) -> &'static str {
    use std::os::unix::fs::PermissionsExt;
    if meta.permissions().mode() & 0o100 != 0 {
        "100755"
    } else {
        "100644"
    }
}

#[cfg(not(unix))]
fn file_mode(_: &std::fs::Metadata) -> &'static str {
    "100644"
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Longer than the window in which a file's times are too close to its
    /// reading to vouch for its bytes.
    const SETTLED: Duration = Duration::from_millis(2100);

    fn sha(bytes: &[u8]) -> Option<String> {
        Some(hex::encode(ring::digest::digest(&SHA256, bytes)))
    }

    /// Rewrite `path` with `bytes` and put its modification time back.
    fn rewrite_with_old_mtime(path: &Path, bytes: &[u8]) {
        let was = std::fs::metadata(path).unwrap().modified().unwrap();
        // Later than any file time's step, so the change time moves.
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(was).unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().modified().unwrap(), was);
    }

    fn entry(found: Found) -> (Entry, Read) {
        match found {
            Found::Entry(e, read) => (e, read),
            _ => panic!("not read as a file"),
        }
    }

    #[test]
    fn an_inputs_digest_covers_the_inputs_and_what_is_under_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        for path in ["a/x", "a/sub/z", "ab/x", "b/y", "other"] {
            write(path, "0");
        }
        let inputs = |list: &[&str]| -> Vec<String> { list.iter().map(|i| (*i).into()).collect() };
        let of = |list: &[&str]| {
            digest(&root, Source::Manifest)
                .unwrap()
                .inputs_digest(&root, &inputs(list))
                .unwrap()
        };
        let (folder, file) = (of(&["a"]), of(&["b/y"]));
        assert!(
            folder.starts_with("sha256:") && folder.len() == 71,
            "{folder}"
        );
        assert_ne!(folder, file);
        // A folder may end in `/`, and saying an input twice, or one under
        // another, changes nothing.
        assert_eq!(of(&["a/"]), folder);
        assert_eq!(of(&["a", "a", "a/sub"]), folder);
        // Inputs that name nothing cover nothing, whichever they are.
        assert_eq!(of(&["not/here/yet"]), of(&["nor/this"]));
        assert_ne!(of(&["not/here/yet"]), folder);

        // How much the inputs cover, and which of them cover nothing.
        let covered = digest(&root, Source::Manifest)
            .unwrap()
            .inputs(&root, &inputs(&["a", "typo/", "b/y", "a/x", "ab/y"]))
            .unwrap();
        assert_eq!(covered.entries, 3);
        assert_eq!(covered.empty, ["typo/", "ab/y"]);
        let nothing = digest(&root, Source::Manifest)
            .unwrap()
            .inputs(&root, &inputs(&["not/here/yet"]))
            .unwrap();
        assert_eq!((nothing.entries, nothing.empty.len()), (0, 1));

        // What is outside the inputs does not count: neither another file
        // nor a folder whose name the input only begins.
        write("other", "1");
        write("ab/x", "1");
        assert_eq!((of(&["a"]), of(&["b/y"])), (folder.clone(), file.clone()));
        // What is under them does: changed, added or deleted.
        write("a/sub/z", "1");
        let changed = of(&["a"]);
        assert_ne!(changed, folder);
        write("a/new", "n");
        let added = of(&["a"]);
        assert_ne!(added, changed);
        std::fs::remove_file(root.join("a/sub/z")).unwrap();
        std::fs::remove_file(root.join("a/new")).unwrap();
        write("a/sub/z", "0");
        assert_eq!(of(&["a"]), folder, "the same files again");
        std::fs::remove_file(root.join("a/sub/z")).unwrap();
        assert_ne!(of(&["a"]), folder);
        assert_eq!(of(&["b/y"]), file);
        write("b/y", "1");
        assert_ne!(of(&["b/y"]), file);
    }

    #[test]
    fn an_inputs_digest_names_files_from_the_project_folder() {
        // The same project, as the judged root and as a folder inside it:
        // inputs are paths from the project folder, so its checks' inputs
        // digests are the same.
        let tmp = tempfile::tempdir().unwrap();
        let (alone, outer) = (tmp.path().join("alone"), tmp.path().join("outer"));
        let inner = outer.join("pkg/project");
        for project in [&alone, &inner] {
            std::fs::create_dir_all(project.join("src")).unwrap();
            std::fs::write(project.join("src/lib"), "code").unwrap();
            std::fs::write(project.join("notes"), "n").unwrap();
        }
        // A folder of the same name beside the project is not its input.
        std::fs::create_dir_all(outer.join("src")).unwrap();
        std::fs::write(outer.join("src/lib"), "other code").unwrap();
        let src = ["src".to_owned()];
        let whole = digest(&outer, Source::Manifest).unwrap();
        let want = digest(&alone, Source::Manifest)
            .unwrap()
            .inputs_digest(&alone, &src)
            .unwrap();
        assert_eq!(whole.inputs_digest(&inner, &src).unwrap(), want);
        assert_ne!(whole.inputs_digest(&outer, &src).unwrap(), want);
        // A folder that is not among the digested files has no inputs there.
        let e = whole.inputs_digest(&alone, &src).unwrap_err().to_string();
        assert!(e.contains("is not among the files digested"), "{e}");
    }

    #[test]
    fn a_kept_hash_stands_only_while_the_status_is_the_same() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, folder) = (tmp.path().join("root"), tmp.path().join("cache"));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("a.txt");
        std::fs::write(&path, "one\n").unwrap();
        // A hash no bytes have, kept for the file as it is, by a reading
        // that began well after the file's times.
        let later = cache::now() + 10_000_000_000;
        let planted = Hashed {
            stamp: Stamp::of(&std::fs::symlink_metadata(&path).unwrap()).unwrap(),
            sha256: [7; 32],
            pointer: false,
        };
        Hashes::open(&folder, &root)
            .unwrap()
            .save(later, &[("a.txt", planted)]);
        let kept = Hashes::open(&folder, &root).unwrap();
        let read = |started| entry(read_entry(&path, "a.txt", started, Some(&kept)).unwrap());

        // It stands in for the read while nothing differs.
        let (e, r) = read(later);
        assert_eq!(e.sha256, Some(hex::encode([7; 32])));
        assert!(r.spared);
        // But not for a reading too close to the file's times to tell.
        let (e, r) = read(cache::now());
        assert_eq!(e.sha256, sha(b"one\n"));
        assert!(!r.spared);
        // Other bytes of the same size, with the modification time put
        // back: the change time differs, so the file is read.
        rewrite_with_old_mtime(&path, b"two\n");
        let (e, r) = read(later);
        assert_eq!(e.sha256, sha(b"two\n"));
        assert!(!r.spared);
    }

    #[test]
    fn a_tracked_list_is_one_path_per_line() {
        let list = TrackedList::parse(b"a\n\nsrc/b c.txt\r\n \n.gitignore\nlast").unwrap();
        assert_eq!(list.paths, ["a", "src/b c.txt", " ", ".gitignore", "last"]);
        assert_eq!(TrackedList::parse(b"").unwrap().paths, [""; 0]);
        for (bad, says) in [
            (
                &b"a\n/etc/passwd\n"[..],
                "line 2 (\"/etc/passwd\") is absolute",
            ),
            (b"../a", "line 1 (\"../a\") holds `.`, `..` or a drive"),
            (b"a\r\n\r\na/../../x\r\n", "line 3 (\"a/../../x\") holds"),
            (b"a/./b", "holds `.`"),
            (b"./a", "holds `.`"),
            (b"a/..", "holds `.`"),
            (b"a\nb\xff\n", "line 2 (\"b\u{fffd}\") is not UTF-8"),
        ] {
            let e = TrackedList::parse(bad).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
        // Git's quoted form of a name, with or without `core.quotePath`.
        for quoted in [
            &b"a\n\"caf\\303\\251.txt\"\n"[..],
            b"a\r\n\"a\\tb\"\r\n",
            b"x\n\"y",
        ] {
            let e = TrackedList::parse(quoted).unwrap_err();
            assert!(
                e.contains("line 2 (\"") && e.contains("starts with `\"`"),
                "{e}"
            );
            assert!(
                e.contains("git -c core.quotePath=false ls-tree -r --name-only HEAD"),
                "{e}"
            );
        }
        // A `"` anywhere else is a byte of the name.
        assert_eq!(TrackedList::parse(b"a\"b\"\n").unwrap().paths, ["a\"b\""]);
        // Names that only look like those.
        let odd = TrackedList::parse(b"..a/b..\n.../c\na/.b\n").unwrap();
        assert_eq!(odd.paths.len(), 3);
        let missing = TrackedList::read(Path::new("/nonexistent/tracked")).unwrap_err();
        assert!(missing.to_string().contains("cannot be read"), "{missing}");
    }

    #[test]
    fn a_digest_is_the_same_whatever_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, folder) = (tmp.path().join("root"), tmp.path().join("cache"));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.txt"), "one\n").unwrap();
        std::fs::write(root.join("b.txt"), "b\n").unwrap();
        let plain = || digest(&root, Source::Manifest).unwrap();
        let cached = || digest_with(&root, Source::Manifest, Some(&folder), None).unwrap();
        let kept = || -> Vec<PathBuf> {
            let listing = std::fs::read_dir(&folder).unwrap();
            listing.map(|e| e.unwrap().path()).collect()
        };
        std::thread::sleep(SETTLED);

        // The first digest keeps the hashes, outside the files; the second
        // reads no file, and changes nothing kept.
        let first = cached();
        assert_eq!(first.digest(), plain().digest());
        assert_eq!(first.binding.stamps.len(), 2);
        let [file] = &kept()[..] else {
            panic!("one file is kept: {:?}", kept());
        };
        let written = std::fs::read(file).unwrap();
        assert_eq!(cached(), first);
        assert_eq!(std::fs::read(file).unwrap(), written);

        // A rewrite the size and modification time do not show is read.
        rewrite_with_old_mtime(&root.join("src/a.txt"), b"two\n");
        let second = cached();
        assert_ne!(second.digest(), first.digest());
        assert_eq!(second.digest(), plain().digest());
        assert_eq!(cached().digest(), plain().digest());

        // Garbage, or nothing, where the hashes were kept: only slower.
        for damage in [&b"garbage"[..], &written[..written.len() - 1], b""] {
            std::fs::write(file, damage).unwrap();
            assert_eq!(cached().digest(), plain().digest());
        }
        // And an older copy put back, with the rewritten file's first hash.
        std::fs::write(file, &written).unwrap();
        assert_eq!(cached().digest(), plain().digest());
    }

    #[test]
    fn after_the_checks_only_a_changed_status_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for name in ["same.txt", "touched.txt", "rewritten.txt", "grown.txt"] {
            std::fs::write(root.join(name), "one\n").unwrap();
        }
        // Too fresh to tell: every file is read again, as before.
        let fresh = digest(root, Source::Manifest).unwrap();
        assert!(fresh.binding.stamps.is_empty());
        assert_eq!(changed_since(&fresh).unwrap(), []);

        std::thread::sleep(SETTLED);
        let before = digest(root, Source::Manifest).unwrap();
        assert_eq!(before.binding.stamps.len(), 4);
        assert_eq!(changed_since(&before).unwrap(), []);
        // Touched with the same bytes: read, and found the same.
        let touched = std::fs::File::options()
            .write(true)
            .open(root.join("touched.txt"))
            .unwrap();
        touched.set_modified(std::time::SystemTime::now()).unwrap();
        assert_eq!(changed_since(&before).unwrap(), []);
        rewrite_with_old_mtime(&root.join("rewritten.txt"), b"two\n");
        rewrite_with_old_mtime(&root.join("grown.txt"), b"longer\n");
        let changed: Vec<String> = changed_since(&before)
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(changed, ["grown.txt (changed)", "rewritten.txt (changed)"]);
    }

    #[test]
    fn the_top_and_the_commit_come_from_one_git() {
        let out = |status: i32, stdout: &str| {
            use std::os::unix::process::ExitStatusExt;
            Output {
                status: std::process::ExitStatus::from_raw(status << 8),
                stdout: stdout.into(),
                stderr: b"fatal: not a work tree".to_vec(),
            }
        };
        let both = top_and_commit_of(out(0, "/work/p\nabc123\n")).unwrap();
        assert_eq!(both, ("/work/p".into(), Some("abc123".into())));
        // Before the first commit, git prints the top and fails at HEAD.
        let unborn = top_and_commit_of(out(1, "/work/p\n")).unwrap();
        assert_eq!(unborn, ("/work/p".into(), None));
        let named_oddly = top_and_commit_of(out(1, "/work/a\nb\n")).unwrap();
        assert_eq!(named_oddly, ("/work/a\nb".into(), None));
        // No top: git's own reason.
        let none = top_and_commit_of(out(128, "")).unwrap_err();
        assert!(none.to_string().contains("not a work tree"), "{none}");
    }
}
