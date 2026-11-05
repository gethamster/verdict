//! Where the programs that judge the files come from.
//!
//! sh and git, which decide what the files are and how a check ended, are
//! found only in PATH directories that are absolute and lie outside the
//! judged root: the top of the git work tree holding the files (the nearest
//! ancestor with `.git`), else the project directory. A directory or program
//! is inside when its path as written or its real path (links resolved) is
//! under the root, so neither a link into the files nor a link from inside
//! them to elsewhere counts as outside. git runs with a PATH of only the
//! directories outside, so the files cannot supply a program it runs either.
//!
//! A check's own commands are the project's business: its PATH keeps every
//! absolute directory, in order, so an activated `.venv` still works, and
//! drops only relative ones, which would be read in the project. The
//! directories inside the files it keeps become a limitation of the verdict.

use crate::{Error, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The PATH directories, seen from one set of judged files.
pub struct Tools {
    /// The judged root as written and with links resolved.
    root: PathBuf,
    real_root: PathBuf,
    /// Every absolute directory on PATH, in order.
    dirs: Vec<PathBuf>,
    /// The PATH entries that are not absolute, which nothing uses.
    relative: Vec<String>,
}

impl Tools {
    /// For the files at `dir`. Fails if their root cannot be resolved, since
    /// then nothing could be told to be outside it.
    pub fn for_files(dir: &Path) -> Result<Self> {
        let unresolved = || {
            Error::Local(format!(
                "cannot resolve {} to tell the programs outside it apart",
                dir.display()
            ))
        };
        let written = std::path::absolute(dir).map_err(|_| unresolved())?;
        let real = absolute(dir).ok_or_else(unresolved)?;
        let is_top = |d: &&Path| d.join(".git").symlink_metadata().is_ok();
        let real_root = real.ancestors().find(is_top).unwrap_or(&real).to_owned();
        let root = written
            .ancestors()
            .find(is_top)
            .unwrap_or(&written)
            .to_owned();
        let unset = if cfg!(unix) { "/usr/bin:/bin" } else { "" };
        let path = std::env::var_os("PATH").unwrap_or_else(|| unset.into());
        let (dirs, relative): (Vec<PathBuf>, Vec<PathBuf>) =
            std::env::split_paths(&path).partition(|d| d.is_absolute());
        let relative = relative
            .iter()
            .map(|d| match d.to_string_lossy() {
                s if s.is_empty() => "(empty)".to_owned(),
                s => s.into_owned(),
            })
            .collect();
        Ok(Self {
            root,
            real_root,
            dirs,
            relative,
        })
    }

    /// The PATH entries that are not absolute, which a check does not get, if
    /// any: for a command that was not found.
    pub fn dropped(&self) -> Option<String> {
        (!self.relative.is_empty()).then(|| {
            format!(
                "PATH entries that are not absolute are not used: {}",
                self.relative.join(", ")
            )
        })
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
        for rel in self.dirs.iter().filter_map(|d| self.inside(d)) {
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

    /// Whether `p` is outside the judged root, both as written and with
    /// links resolved.
    pub fn outside(&self, p: &Path) -> bool {
        self.inside(p).is_none()
    }

    /// `p` relative to the judged root (`.` for the root itself), if it is
    /// inside as written or with links resolved.
    fn inside(&self, p: &Path) -> Option<String> {
        let written = std::path::absolute(p).ok();
        let real = absolute(p);
        let rel = [
            (written.as_deref(), &self.root),
            (written.as_deref(), &self.real_root),
            (real.as_deref(), &self.real_root),
            (real.as_deref(), &self.root),
        ]
        .into_iter()
        .find_map(|(p, root)| p?.strip_prefix(root).ok())?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        Some(if rel.is_empty() { ".".into() } else { rel })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_that_cannot_be_resolved_is_an_error() {
        // With no root, every folder would look outside it.
        assert!(Tools::for_files(Path::new("")).is_err());
    }
}
