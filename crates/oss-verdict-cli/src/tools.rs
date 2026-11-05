//! The programs that judge the files come from outside them.
//!
//! sh, git and every command a check runs are found only in PATH directories
//! that are absolute and lie outside the judged root: the top of the git work
//! tree holding the files (the nearest ancestor with `.git`), else the
//! project directory. Directories are compared by their real paths, so a link
//! into the files does not count as outside, and neither does a program
//! that is itself such a link. Each of those programs also runs with a PATH
//! of only those directories.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The PATH directories outside one set of judged files.
pub struct Tools {
    root: PathBuf,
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
        let mut tools = Self {
            root,
            dirs: Vec::new(),
        };
        tools.dirs = std::env::split_paths(&path)
            .filter(|d| d.is_absolute() && tools.outside(d))
            .collect();
        tools
    }

    /// The PATH to run programs on the files with.
    pub fn path(&self) -> OsString {
        std::env::join_paths(&self.dirs).unwrap_or_default()
    }

    /// `exe` in those directories, in order, where it is a file outside the
    /// judged root (see [`Tools::outside`]).
    pub fn find<'a>(&'a self, exe: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
        self.dirs
            .iter()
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
