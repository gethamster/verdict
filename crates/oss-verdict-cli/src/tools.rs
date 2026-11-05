//! Where the programs that judge the files come from.
//!
//! sh and git, which decide what the files are and how a check ended, are
//! found only in PATH directories that are absolute and lie outside the
//! judged root: the top of the git work tree holding the files (the nearest
//! ancestor with `.git`), else the project directory. Directories are
//! compared by their real paths, so a link into the files does not count as
//! outside, and neither does a program that is itself such a link. git runs
//! with a PATH of only those directories, so the files cannot supply a
//! program it runs either.
//!
//! A check's own commands are the project's business: its PATH keeps every
//! absolute directory, in order, so an activated `.venv` still works, and
//! drops only relative ones, which would be read in the project. The
//! directories inside the files it keeps become a limitation of the verdict.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The PATH directories, seen from one set of judged files.
pub struct Tools {
    root: PathBuf,
    /// Every absolute directory on PATH, in order.
    dirs: Vec<PathBuf>,
}

impl Tools {
    /// For the files at `dir`.
    pub fn for_files(dir: &Path) -> Self {
        let dir = absolute(dir).unwrap_or_else(|| dir.to_owned());
        let root = dir
            .ancestors()
            .find(|d| d.join(".git").symlink_metadata().is_ok())
            .unwrap_or(&dir)
            .to_owned();
        let unset = if cfg!(unix) { "/usr/bin:/bin" } else { "" };
        let path = std::env::var_os("PATH").unwrap_or_else(|| unset.into());
        let dirs = std::env::split_paths(&path)
            .filter(|d| d.is_absolute())
            .collect();
        Self { root, dirs }
    }

    /// The directories outside the files, in order.
    fn outside_dirs(&self) -> impl Iterator<Item = &PathBuf> + '_ {
        self.dirs.iter().filter(|d| self.outside(d))
    }

    /// The PATH for sh's and git's lookups, and for git itself: only the
    /// directories outside the files.
    pub fn path(&self) -> OsString {
        std::env::join_paths(self.outside_dirs()).unwrap_or_default()
    }

    /// The PATH a check runs with: every absolute directory, in order.
    pub fn check_path(&self) -> OsString {
        std::env::join_paths(&self.dirs).unwrap_or_default()
    }

    /// The limitation for the directories on a check's PATH that are inside
    /// the files, if any, named relative to the judged root.
    pub fn limitation(&self) -> Option<String> {
        let mut inside: Vec<String> = Vec::new();
        for d in self.dirs.iter().filter(|d| !self.outside(d)) {
            let Some(real) = absolute(d) else { continue };
            let Ok(rel) = real.strip_prefix(&self.root) else {
                continue;
            };
            let rel = match rel.to_string_lossy().replace('\\', "/") {
                r if r.is_empty() => ".".to_owned(),
                r => r,
            };
            if !inside.contains(&rel) {
                inside.push(rel);
            }
        }
        (!inside.is_empty()).then(|| {
            format!(
                "commands found through PATH directories inside the judged files were trusted: {}",
                inside.join(", ")
            )
        })
    }

    /// `exe` in the directories outside the files, in order, where it is a
    /// file outside them too (see [`Tools::outside`]).
    pub fn find<'a>(&'a self, exe: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
        self.outside_dirs()
            .map(move |d| d.join(exe))
            .filter(|p| p.is_file() && self.outside(p))
    }

    /// Whether the real path of `p` is outside the judged root.
    pub fn outside(&self, p: &Path) -> bool {
        absolute(p).is_some_and(|real| !real.starts_with(&self.root))
    }
}

/// `path` made absolute, resolving links in the part of it that exists.
pub(crate) fn absolute(path: &Path) -> Option<PathBuf> {
    let full = std::env::current_dir().ok()?.join(path);
    let mut existing = full.as_path();
    let mut rest = Vec::new();
    while !existing.exists() {
        rest.push(existing.file_name()?);
        existing = existing.parent()?;
    }
    let mut out = existing.canonicalize().ok()?;
    out.extend(rest.into_iter().rev());
    Some(out)
}
