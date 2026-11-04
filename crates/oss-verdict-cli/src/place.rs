//! Where records are kept: a local store (a SQLite file by default) or a
//! running service.
//!
//! The choice, first match wins:
//! 1. `--server URL` or `--store URL` on the command line;
//! 2. `$OSS_VERDICT_SERVER` or `$OSS_VERDICT_STORE` (setting both is an error);
//! 3. `sqlite://` + [`default_store_path`].
//!
//! `$DATABASE_URL` is never read: it usually names the application's own
//! database, and oss-verdict uses Postgres only when pointed at it.

use crate::api::Api;
use crate::{Error, Result};
use oss_verdict_store::{OpenError, StoreUrl};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// A store opened in this process.
    Local(StoreUrl),
    /// A running oss-verdict service.
    Server(String),
}

const FIX: &str = "choose another with --store or $OSS_VERDICT_STORE";

impl Place {
    /// Resolve the flags and environment.
    pub fn choose(store: Option<String>, server: Option<String>) -> Result<Self> {
        let set = |v: Option<String>| v.filter(|s| !s.trim().is_empty());
        let env = |name: &str| set(std::env::var(name).ok());
        match (set(store), set(server)) {
            (Some(_), Some(_)) => Err(Error::Usage(
                "use either --store or --server, not both".into(),
            )),
            (Some(store), None) => Self::store(&store),
            (None, Some(server)) => Ok(Self::Server(server)),
            (None, None) => match (env("OSS_VERDICT_STORE"), env("OSS_VERDICT_SERVER")) {
                (Some(_), Some(_)) => Err(Error::Usage(
                    "$OSS_VERDICT_STORE and $OSS_VERDICT_SERVER are both set; unset one".into(),
                )),
                (Some(store), None) => Self::store(&store),
                (None, Some(server)) => Ok(Self::Server(server)),
                (None, None) => Ok(Self::Local(StoreUrl::Sqlite(default_store_path()?))),
            },
        }
    }

    fn store(url: &str) -> Result<Self> {
        StoreUrl::parse(url)
            .map(Self::Local)
            .map_err(|e| Error::Usage(format!("--store: {e}")))
    }

    /// Whether nothing outlives this process, so a run may freeze its own
    /// contract.
    pub fn keeps_nothing(&self) -> bool {
        *self == Self::Local(StoreUrl::Memory)
    }

    /// Connect: open the local store (creating a SQLite file and its folder
    /// if needed, and applying migrations), or set up the client for the
    /// service.
    pub async fn connect(&self) -> Result<Api> {
        let url = match self {
            Self::Server(base) => return Api::remote(base),
            Self::Local(url) => url,
        };
        if let StoreUrl::Sqlite(path) = url {
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                create_private_dir(dir).map_err(|e| {
                    Error::Usage(format!(
                        "cannot keep records in {}: {}. Fix it, or {FIX}.",
                        dir.display(),
                        e.kind()
                    ))
                })?;
            }
        }
        match url.open(true).await {
            Ok(store) => Ok(Api::local(store)),
            Err(OpenError::Unreachable(at)) => Err(Error::StoreUnreachable(format!(
                "nothing answers at {at}. Start it, or {FIX}."
            ))),
            Err(OpenError::Refused { at, reason }) => Err(Error::Usage(format!(
                "cannot use the store {at}: {reason}. Fix it, or {FIX}."
            ))),
        }
    }
}

/// The default local store: `verdicts.db` in the per-user data folder.
///
/// - macOS: `~/Library/Application Support/oss-verdict`
/// - Windows: `%LOCALAPPDATA%\oss-verdict`
/// - elsewhere: `$XDG_DATA_HOME/oss-verdict`, or `~/.local/share/oss-verdict`
pub fn default_store_path() -> Result<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let missing = |what: &str| {
        Error::Usage(format!(
            "cannot find {what} to keep records in; {FIX} (for example sqlite://verdicts.db)"
        ))
    };
    let base = if cfg!(windows) {
        var("LOCALAPPDATA").ok_or_else(|| missing("%LOCALAPPDATA%"))?
    } else if cfg!(target_os = "macos") {
        var("HOME")
            .ok_or_else(|| missing("your home directory"))?
            .join("Library/Application Support")
    } else {
        match var("XDG_DATA_HOME") {
            Some(p) => p,
            None => var("HOME")
                .ok_or_else(|| missing("your home directory"))?
                .join(".local/share"),
        }
    };
    Ok(base.join("oss-verdict").join("verdicts.db"))
}

/// Create `dir` and its parents. Folders this creates are private to the user.
fn create_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}
