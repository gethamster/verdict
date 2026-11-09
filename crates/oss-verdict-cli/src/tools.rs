//! Where the programs that judge the files come from.
//!
//! sh and git, which decide what the files are and how a check ended, are
//! found only in PATH directories that are absolute and lie outside the
//! judged root: the nearest folder above the files whose `.git` is a
//! repository, as git finds it (so a stray empty `.git` cannot move it in),
//! else the project directory. A directory or program is inside when its path as written or
//! its real path (links resolved) is under the root, so neither a link into
//! the files nor a link from inside them to elsewhere counts as outside. git
//! runs with a PATH of only the directories outside, so a program it looks
//! up by name (a filter driver from your git config, say) is not one of the
//! files.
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
    /// The judged root as written (absolute, links kept).
    root: PathBuf,
    /// The judged root with links resolved.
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
        let unresolved = |e: std::io::Error| {
            Error::Local(format!(
                "cannot resolve {} to tell the programs outside it apart: {e}",
                dir.display()
            ))
        };
        let written = std::path::absolute(dir).map_err(unresolved)?;
        let real = absolute(dir).map_err(unresolved)?;
        let top = |p: &Path| repository_top(p).unwrap_or_else(|| p.to_owned());
        let (root, real_root) = (top(&written), top(&real));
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

    /// The judged root, links resolved.
    pub fn real_root(&self) -> &Path {
        &self.real_root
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
        for d in self.dirs.iter().filter(|d| !self.outside(d)) {
            // Relative to the root, or as written when only a link leads in.
            let name = self.inside(d).unwrap_or_else(|| d.display().to_string());
            if !inside.contains(&name) {
                inside.push(name);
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

    /// `exe` in the directories inside the files: never used, but worth
    /// naming when it is the only one.
    pub fn find_inside<'a>(&'a self, exe: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
        self.dirs
            .iter()
            .filter(|d| !self.outside(d))
            .map(move |d| d.join(exe))
            .filter(|p| p.is_file())
    }

    /// Whether `p` is outside the judged root: as written, and at every step
    /// of following it, link by link (see [`Tools::passes_through`]).
    pub fn outside(&self, p: &Path) -> bool {
        self.inside(p).is_none() && !self.passes_through(p)
    }

    /// Whether following `p` component by component, resolving each link as
    /// it comes, ever reaches a path inside the judged root: through an alias
    /// of the root, a link inside the files, or a link into them. A path that
    /// cannot be followed counts as inside.
    fn passes_through(&self, p: &Path) -> bool {
        use std::path::Component;
        let Ok(start) = std::path::absolute(p) else {
            return true;
        };
        let under = |p: &Path| p.starts_with(&self.root) || p.starts_with(&self.real_root);
        let mut pending: Vec<PathBuf> = start
            .components()
            .rev()
            .map(|c| PathBuf::from(c.as_os_str()))
            .collect();
        let mut at = PathBuf::new();
        let mut links = 0;
        while let Some(next) = pending.pop() {
            match next.components().next() {
                Some(Component::ParentDir) => {
                    at.pop();
                    continue;
                }
                Some(Component::CurDir) => continue,
                _ => at.push(&next),
            }
            if under(&at) {
                return true;
            }
            if let Ok(target) = std::fs::read_link(&at) {
                links += 1;
                if links > 40 {
                    return true;
                }
                at.pop();
                pending.extend(
                    target
                        .components()
                        .rev()
                        .map(|c| PathBuf::from(c.as_os_str())),
                );
            }
        }
        under(&at)
    }

    /// `p` relative to the judged root (`.` for the root itself), if it is
    /// inside as written or with links resolved.
    fn inside(&self, p: &Path) -> Option<String> {
        let written = std::path::absolute(p).ok();
        let real = absolute(p).ok();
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

/// The folder at or above `dir` whose `.git` is a repository, as git finds
/// it: the nearest one, not looking in or above a folder named in
/// `GIT_CEILING_DIRECTORIES`. A `.git` that is not a repository (an empty
/// folder, say) does not count, as git skips it too.
pub(crate) fn repository_top(dir: &Path) -> Option<PathBuf> {
    let ceilings: Vec<PathBuf> = std::env::var_os("GIT_CEILING_DIRECTORIES")
        .map(|v| {
            std::env::split_paths(&v)
                .filter(|c| c.is_absolute())
                .flat_map(|c| [c.canonicalize().ok(), Some(c)])
                .flatten()
                .collect()
        })
        .unwrap_or_default();
    for (i, d) in dir.ancestors().enumerate() {
        if i > 0 && ceilings.iter().any(|c| c == d) {
            return None;
        }
        if is_repository(&d.join(".git")) {
            return Some(d.to_owned());
        }
    }
    None
}

/// Whether `dotgit` is a repository's `.git`, as git would take it: a git
/// directory, or a file naming one (`gitdir: …`, as a submodule or linked
/// worktree has).
pub(crate) fn is_repository(dotgit: &Path) -> bool {
    // As git's is_git_directory: a HEAD that is a ref or an object id, and
    // objects/ and refs/ here or in the folder `commondir` names.
    let is_git_dir = |d: &Path| {
        let common = std::fs::read_to_string(d.join("commondir"))
            .ok()
            .map(|c| d.join(c.trim_end()));
        let shared = common.as_deref().unwrap_or(d);
        valid_head(&d.join("HEAD"))
            && shared.join("objects").is_dir()
            && shared.join("refs").is_dir()
    };
    if dotgit.is_dir() {
        return is_git_dir(dotgit);
    }
    let Ok(text) = std::fs::read_to_string(dotgit) else {
        return false;
    };
    let Some(target) = text.strip_prefix("gitdir: ").map(str::trim_end) else {
        return false;
    };
    dotgit
        .parent()
        .is_some_and(|parent| is_git_dir(&parent.join(target)))
}

/// Whether `head` is a HEAD git would read: `ref: refs/…`, an object id, or
/// a link into `refs/`.
fn valid_head(head: &Path) -> bool {
    if let Ok(target) = std::fs::read_link(head) {
        return target.starts_with("refs");
    }
    let Ok(text) = std::fs::read_to_string(head) else {
        return false;
    };
    let text = text.trim_end();
    text.strip_prefix("ref: ")
        .is_some_and(|r| r.starts_with("refs/"))
        || (matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `path` made absolute, resolving links in the part of it that exists.
pub(crate) fn absolute(path: &Path) -> std::io::Result<PathBuf> {
    let full = std::env::current_dir()?.join(path);
    let mut existing = full.as_path();
    let mut rest = Vec::new();
    let unnamed = || std::io::Error::other("no part of it exists");
    while !existing.exists() {
        rest.push(existing.file_name().ok_or_else(unnamed)?);
        existing = existing.parent().ok_or_else(unnamed)?;
    }
    let mut out = existing.canonicalize()?;
    out.extend(rest.into_iter().rev());
    Ok(out)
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
