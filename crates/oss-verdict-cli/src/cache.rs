//! File hashes kept between runs, so a later run need not read a file that
//! cannot have changed.
//!
//! One file per judged root, in the user's cache folder ([`default_dir`]),
//! never among the judged files. It holds, for each regular file, the
//! SHA-256 of its bytes beside the file's status when they were read (a
//! [`Stamp`]). A kept hash stands in for reading a file only while the
//! file's status is the same in every field, and only if its times were
//! safely older than the moment the hashing began (git's rule for racy
//! timestamps: a file changed in the same instant it was read would look
//! unchanged). The change time is the anchor: a program can set a file's
//! modification time back, but not its change time.
//!
//! What is kept is only ever a way to skip a read. A file that is missing,
//! cut short, from another version, another user or another root, or whose
//! checksum does not match is ignored whole, and every file is read. It is
//! written to a temporary file and renamed, so runs at the same time each
//! read one whole file. Nothing here is an error: a cache that cannot be
//! read or written costs time only.
//!
//! Without a change time (off Unix), nothing is kept.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The first bytes of a cache file: its format's version.
const MAGIC: &[u8] = b"oss-verdict file hashes 1\n";

/// How much older than the reading a file's times must be for its status to
/// vouch for its bytes, in nanoseconds: the coarsest file times in use
/// (FAT's) step by 2 seconds.
const RACY_NANOS: i128 = 2_000_000_000;

/// Cache files not written for this long are removed: their projects are
/// gone, or will be read once more.
const STALE: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 3600);

/// Where file hashes are kept, if this platform has a change time to trust.
///
/// - macOS: `~/Library/Caches/oss-verdict`
/// - elsewhere on Unix: `$XDG_CACHE_HOME/oss-verdict`, or `~/.cache/oss-verdict`
pub fn default_dir() -> Option<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = if !cfg!(unix) {
        return None;
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Caches")
    } else {
        match var("XDG_CACHE_HOME") {
            Some(p) => p,
            None => var("HOME")?.join(".cache"),
        }
    };
    Some(base.join("oss-verdict"))
}

/// Now, in nanoseconds since the Unix epoch, on the clock file times use.
pub(crate) fn now() -> i128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        // Before 1970, nothing is older than now: every file is read.
        .map_or(i128::MIN, |d| d.as_nanos() as i128)
}

/// Everything in a file's status that changes when its bytes do. The change
/// time cannot be set by a program, so a rewrite that puts the size and the
/// modification time back still differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    /// The whole mode: the file's kind and its permissions.
    mode: u32,
    /// Modified and changed, in nanoseconds since the epoch.
    mtime: i128,
    ctime: i128,
}

impl Stamp {
    #[cfg(unix)]
    pub(crate) fn of(meta: &std::fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let nanos = |secs: i64, nanos: i64| i128::from(secs) * 1_000_000_000 + i128::from(nanos);
        Some(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.size(),
            mode: meta.mode(),
            mtime: nanos(meta.mtime(), meta.mtime_nsec()),
            ctime: nanos(meta.ctime(), meta.ctime_nsec()),
        })
    }

    /// No change time to trust: every file is read.
    #[cfg(not(unix))]
    pub(crate) fn of(_: &std::fs::Metadata) -> Option<Self> {
        None
    }

    /// Whether both times are safely older than `at`, so a change after `at`
    /// cannot leave them as they are.
    pub(crate) fn settled(&self, at: i128) -> bool {
        self.mtime.max(self.ctime) < at.saturating_sub(RACY_NANOS)
    }
}

/// A file's hash, with the status that vouches for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Hashed {
    pub(crate) stamp: Stamp,
    pub(crate) sha256: [u8; 32],
    /// Whether the bytes are a Git LFS pointer.
    pub(crate) pointer: bool,
}

/// The hashes kept for one judged root.
pub(crate) struct Hashes {
    file: PathBuf,
    /// The root, links resolved, as the file names it.
    root: Vec<u8>,
    /// When the hashing that wrote the file began.
    written: i128,
    hashes: HashMap<String, Hashed>,
}

impl Hashes {
    /// What `folder` keeps for the files at `root`: nothing yet if its file
    /// is missing or does not check out. None if `folder` is among the
    /// files, or the root cannot be resolved: then nothing is kept at all.
    pub(crate) fn open(folder: &Path, root: &Path) -> Option<Self> {
        let real = root.canonicalize().ok()?;
        if crate::tools::absolute(folder).ok()?.starts_with(&real) {
            return None;
        }
        let root = real.as_os_str().as_encoded_bytes().to_vec();
        let name = hex::encode(&sha256(&root)[..16]);
        let mut kept = Self {
            file: folder.join(name),
            root,
            written: i128::MIN,
            hashes: HashMap::new(),
        };
        if let Some((written, hashes)) = std::fs::read(&kept.file)
            .ok()
            .and_then(|bytes| parse(&bytes, &kept.root))
        {
            (kept.written, kept.hashes) = (written, hashes);
        }
        Some(kept)
    }

    /// The kept hash of the file at `path` (from the root) whose status is
    /// now `stamp`, if it still vouches for the bytes: the same status, with
    /// times safely older than when it was hashed and than `started`.
    pub(crate) fn get(&self, path: &str, stamp: &Stamp, started: i128) -> Option<&Hashed> {
        self.hashes
            .get(path)
            .filter(|h| h.stamp == *stamp && stamp.settled(self.written.min(started)))
    }

    pub(crate) fn len(&self) -> usize {
        self.hashes.len()
    }

    /// Keep `hashes` (by path from the root), from a hashing that began at
    /// `started`, in place of what was kept. Whatever fails, nothing is
    /// kept, and the next run reads the files.
    pub(crate) fn save(&self, started: i128, hashes: &[(&str, Hashed)]) {
        let Some(folder) = self.file.parent() else {
            return;
        };
        let mut bytes = MAGIC.to_vec();
        bytes.extend(user().to_le_bytes());
        bytes.extend(started.to_le_bytes());
        put(&mut bytes, &self.root);
        bytes.extend((hashes.len() as u64).to_le_bytes());
        for (path, h) in hashes {
            put(&mut bytes, path.as_bytes());
            let s = &h.stamp;
            bytes.extend(s.dev.to_le_bytes());
            bytes.extend(s.ino.to_le_bytes());
            bytes.extend(s.size.to_le_bytes());
            bytes.extend(s.mode.to_le_bytes());
            bytes.extend(s.mtime.to_le_bytes());
            bytes.extend(s.ctime.to_le_bytes());
            bytes.push(u8::from(h.pointer));
            bytes.extend(h.sha256);
        }
        let sum = sha256(&bytes);
        bytes.extend(sum);
        // A file of its own, renamed into place: readers see the old file or
        // the new one, whole.
        let written = crate::place::create_private_dir(folder)
            .and_then(|()| tempfile::NamedTempFile::new_in(folder))
            .and_then(|mut tmp| {
                tmp.write_all(&bytes)?;
                tmp.persist(&self.file).map_err(|e| e.error)
            });
        if written.is_ok() {
            clear_stale(folder);
        }
    }
}

/// Remove the files in `folder` not written for [`STALE`].
fn clear_stale(folder: &Path) {
    let Ok(listing) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in listing.flatten() {
        let old = entry
            .metadata()
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The user reading the files: what one user can read, another may not.
#[cfg(unix)]
fn user() -> u32 {
    // SAFETY: geteuid only reads the process's own id and cannot fail.
    unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn user() -> u32 {
    0
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    out
}

/// `bytes` with their length before them.
fn put(to: &mut Vec<u8>, bytes: &[u8]) {
    to.extend((bytes.len() as u64).to_le_bytes());
    to.extend(bytes);
}

/// The front of `bytes`, taken off piece by piece; None once they run out.
struct Front<'a>(&'a [u8]);

impl<'a> Front<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (front, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(front)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }

    fn i128(&mut self) -> Option<i128> {
        self.array().map(i128::from_le_bytes)
    }

    /// Bytes with their length before them.
    fn put(&mut self) -> Option<&'a [u8]> {
        let n = self.u64()?;
        self.take(usize::try_from(n).ok()?)
    }
}

/// When a cache file's hashing began and the hashes it keeps, if `bytes` are
/// one written whole by this version, for this user and for `root`.
fn parse(bytes: &[u8], root: &[u8]) -> Option<(i128, HashMap<String, Hashed>)> {
    let (body, sum) = bytes.split_at_checked(bytes.len().checked_sub(32)?)?;
    if sha256(body) != sum {
        return None;
    }
    let mut front = Front(body);
    if front.take(MAGIC.len())? != MAGIC || front.array().map(u32::from_le_bytes)? != user() {
        return None;
    }
    let written = front.i128()?;
    if front.put()? != root {
        return None;
    }
    let count = front.u64()?;
    let mut hashes = HashMap::new();
    for _ in 0..count {
        let path = std::str::from_utf8(front.put()?).ok()?.to_owned();
        let stamp = Stamp {
            dev: front.u64()?,
            ino: front.u64()?,
            size: front.u64()?,
            mode: front.array().map(u32::from_le_bytes)?,
            mtime: front.i128()?,
            ctime: front.i128()?,
        };
        let pointer = match front.take(1)? {
            [0] => false,
            [1] => true,
            _ => return None,
        };
        let sha256 = front.array()?;
        let hashed = Hashed {
            stamp,
            sha256,
            pointer,
        };
        hashes.insert(path, hashed);
    }
    front.0.is_empty().then_some((written, hashes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(ctime: i128) -> Stamp {
        Stamp {
            dev: 1,
            ino: 2,
            size: 3,
            mode: 0o100644,
            mtime: 5,
            ctime,
        }
    }

    fn hashed(ctime: i128) -> Hashed {
        Hashed {
            stamp: stamp(ctime),
            sha256: [7; 32],
            pointer: false,
        }
    }

    /// A cache folder and a root beside it, with what a save at `started`
    /// keeps for `a.txt`.
    fn saved(started: i128) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let (folder, root) = (tmp.path().join("cache"), tmp.path().join("root"));
        std::fs::create_dir(&root).unwrap();
        let kept = Hashes::open(&folder, &root).unwrap();
        assert_eq!(kept.len(), 0);
        kept.save(started, &[("a.txt", hashed(6))]);
        (tmp, folder, root)
    }

    #[test]
    fn a_kept_hash_comes_back_for_the_same_status_only() {
        let later = 6 + RACY_NANOS + 1;
        let (_tmp, folder, root) = saved(later);
        let kept = Hashes::open(&folder, &root).unwrap();
        assert_eq!(kept.get("a.txt", &stamp(6), later), Some(&hashed(6)));
        assert_eq!(kept.get("b.txt", &stamp(6), later), None);
        // A rewrite with the size and the modification time put back still
        // has a new change time.
        assert_eq!(kept.get("a.txt", &stamp(7), later + 1), None);
        for other in [
            Stamp { dev: 9, ..stamp(6) },
            Stamp { ino: 9, ..stamp(6) },
            Stamp {
                size: 9,
                ..stamp(6)
            },
            Stamp {
                mode: 0o100755,
                ..stamp(6)
            },
            Stamp {
                mtime: 4,
                ..stamp(6)
            },
        ] {
            assert_eq!(kept.get("a.txt", &other, later), None, "{other:?}");
        }
    }

    #[test]
    fn times_too_close_to_the_reading_are_not_trusted() {
        // Hashed within the racy window of the file's change: not trusted,
        // however much later it is asked for.
        let (_tmp, folder, root) = saved(6 + RACY_NANOS);
        let kept = Hashes::open(&folder, &root).unwrap();
        assert_eq!(kept.get("a.txt", &stamp(6), i128::MAX), None);
        // And a clock set back since the hashing is not trusted either.
        let (_tmp, folder, root) = saved(6 + RACY_NANOS + 1);
        let kept = Hashes::open(&folder, &root).unwrap();
        assert_eq!(kept.get("a.txt", &stamp(6), 6 + RACY_NANOS), None);
        assert!(!stamp(6).settled(i128::MIN));
    }

    #[test]
    fn a_damaged_file_keeps_nothing() {
        let later = 6 + RACY_NANOS + 1;
        let (_tmp, folder, root) = saved(later);
        let file = Hashes::open(&folder, &root).unwrap().file;
        let good = std::fs::read(&file).unwrap();
        let kept_in = |bytes: &[u8]| {
            std::fs::write(&file, bytes).unwrap();
            Hashes::open(&folder, &root).unwrap().len()
        };
        assert_eq!(kept_in(&good), 1);
        // Every prefix, and every single flipped byte.
        for n in 0..good.len() {
            assert_eq!(kept_in(&good[..n]), 0, "cut to {n} bytes");
        }
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0x40;
            assert_eq!(kept_in(&bad), 0, "byte {i} flipped");
        }
        // Whole, with a right checksum, but of another version or root.
        let resummed = |mut body: Vec<u8>| {
            let sum = sha256(&body);
            body.extend(sum);
            body
        };
        let body = &good[..good.len() - 32];
        assert_eq!(kept_in(&resummed(body.to_vec())), 1);
        let mut version = body.to_vec();
        version[MAGIC.len() - 2] = b'2';
        assert_eq!(kept_in(&resummed(version)), 0);
        let mut longer = body.to_vec();
        longer.push(0);
        assert_eq!(kept_in(&resummed(longer)), 0);
        assert_eq!(parse(&resummed(body.to_vec()), b"/elsewhere"), None);
    }

    #[test]
    fn nothing_is_kept_among_the_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        std::fs::create_dir(&root).unwrap();
        assert!(Hashes::open(&root.join("cache"), &root).is_none());
        assert!(Hashes::open(&root, &root).is_none());
        assert!(Hashes::open(&tmp.path().join("cache"), &root).is_some());
        // A folder that cannot be made keeps nothing, quietly.
        let file = tmp.path().join("file");
        std::fs::write(&file, "").unwrap();
        let kept = Hashes::open(&file.join("cache"), &root).unwrap();
        kept.save(i128::MAX, &[("a.txt", hashed(6))]);
        assert_eq!(Hashes::open(&file.join("cache"), &root).unwrap().len(), 0);
    }
}
