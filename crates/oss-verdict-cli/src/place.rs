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
use oss_verdict_store::{redact_url, OpenError, StoreUrl};
use std::path::{Path, PathBuf};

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
            (Some(store), None) => Self::store(&store, "--store"),
            (None, Some(server)) => Self::server(&server, "--server"),
            (None, None) => match (env("OSS_VERDICT_STORE"), env("OSS_VERDICT_SERVER")) {
                (Some(_), Some(_)) => Err(Error::Usage(
                    "$OSS_VERDICT_STORE and $OSS_VERDICT_SERVER are both set; unset one".into(),
                )),
                (Some(store), None) => Self::store(&store, "$OSS_VERDICT_STORE"),
                (None, Some(server)) => Self::server(&server, "$OSS_VERDICT_SERVER"),
                (None, None) => Ok(Self::Local(StoreUrl::Sqlite(default_store_path()?))),
            },
        }
    }

    /// Refuse a password in the `--store` URL, before anything runs: a
    /// command line is visible to other processes, the checks among them.
    /// `$OSS_VERDICT_STORE` may hold one, since checks never get it.
    pub fn no_password_in_flag(store: Option<&str>) -> Result<()> {
        let postgres = |s: &&str| matches!(StoreUrl::parse(s), Ok(StoreUrl::Postgres(_)));
        let Some(url) = store.filter(postgres) else {
            return Ok(());
        };
        let has_password = match url::Url::parse(url) {
            Ok(u) => u.password().is_some() || u.query_pairs().any(|(name, _)| name == "password"),
            // A URL that cannot be read may still hold one.
            Err(_) => url.contains('@') || url.contains("password="),
        };
        if has_password {
            return Err(Error::Usage(format!(
                "--store takes the database's URL without a password, not {}; give the URL \
                 with its password in $OSS_VERDICT_STORE instead",
                redact_url(url)
            )));
        }
        Ok(())
    }

    fn store(url: &str, from: &str) -> Result<Self> {
        match StoreUrl::parse(&expand_home(url, from)?) {
            Ok(url) => Ok(Self::Local(url)),
            Err(e) => Err(Error::Usage(format!("{from}: {e}"))),
        }
    }

    /// A service is an http(s) URL with a host; anything else is a mistake to
    /// fix, not a service to retry.
    fn server(url: &str, from: &str) -> Result<Self> {
        let ok = url::Url::parse(url)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some());
        if !ok {
            return Err(Error::Usage(format!(
                "{from} takes the service's http(s)://HOST[:PORT], not {}; to keep records in \
                 a database, use --store",
                redact_url(url)
            )));
        }
        // A user or password in the URL would be sent to the service, and
        // shown wherever the URL is.
        if url::Url::parse(url).is_ok_and(|u| !u.username().is_empty() || u.password().is_some()) {
            return Err(Error::Usage(format!(
                "{from} takes the service's URL without a user or password, not {}; give the \
                 service's token in $OSS_VERDICT_TOKEN instead",
                redact_url(url)
            )));
        }
        Ok(Self::Server(url.to_owned()))
    }

    /// Whether nothing outlives this process, so a run may freeze its own
    /// contract.
    pub fn keeps_nothing(&self) -> bool {
        *self == Self::Local(StoreUrl::Memory)
    }

    /// Refuse a store whose file would sit among the files being judged: it
    /// would change them on every write.
    pub fn check_outside(&self, judged: &Path) -> Result<()> {
        let Self::Local(StoreUrl::Sqlite(path)) = self else {
            return Ok(());
        };
        let unresolved = |what: &Path, e: std::io::Error| {
            Error::Local(format!(
                "cannot resolve {} to keep the store outside the files being judged: {e}",
                what.display()
            ))
        };
        let file = crate::tools::absolute(path).map_err(|e| unresolved(path, e))?;
        let root = judged.canonicalize().map_err(|e| unresolved(judged, e))?;
        if file.starts_with(&root) {
            return Err(Error::Usage(format!(
                "the store {} is inside the files being judged ({}), so every write would \
                 change them. Keep it outside: leave --store unset, or {FIX}.",
                file.display(),
                root.display()
            )));
        }
        Ok(())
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
                        in_words(&e)
                    ))
                })?;
            }
        }
        match url.open_with_facts(true).await {
            Ok((store, facts)) => Ok(Api::local_with_facts(store, facts, &url.redacted())),
            Err(OpenError::Unreachable(at)) => Err(Error::StoreUnreachable(format!(
                "nothing answers at {at}. Start it, or {FIX}."
            ))),
            Err(OpenError::Busy(at)) => Err(Error::StoreUnreachable(format!(
                "{at} is busy: another process holds it. Retry, or {FIX}."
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
            "cannot find {what} to keep records in; {FIX}, with a path outside the project"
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

/// `sqlite://~/x` means a path under the home directory, as in a shell: `$HOME`,
/// else `%USERPROFILE%` on Windows. Without either, `~` is refused rather
/// than read as a folder named `~`.
fn expand_home(url: &str, from: &str) -> Result<String> {
    let Some(rest) = url.strip_prefix("sqlite://~/") else {
        return Ok(url.to_owned());
    };
    let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    match set("HOME").or_else(|| set("USERPROFILE").filter(|_| cfg!(windows))) {
        Some(home) => Ok(format!("sqlite://{home}/{rest}")),
        None => Err(Error::Usage(format!(
            "{from}: `~` needs $HOME{}; write the path out instead",
            if cfg!(windows) {
                " or %USERPROFILE%"
            } else {
                ""
            }
        ))),
    }
}

/// An I/O failure in words.
fn in_words(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        AlreadyExists | NotADirectory => "a file is in the way of the folder".into(),
        PermissionDenied => "permission denied".into(),
        ReadOnlyFilesystem => "the file system is read-only".into(),
        kind => kind.to_string(),
    }
}

/// Create `dir` and its parents. On Unix, folders this creates are private to
/// the user (mode 0700). On Windows they inherit the access of the folder
/// they are in: private under the default `%LOCALAPPDATA%`, not necessarily
/// elsewhere.
pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}
