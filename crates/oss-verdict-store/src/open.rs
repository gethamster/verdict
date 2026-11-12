//! Choose a store by URL. Every backend keeps the same records under the same
//! rules; only where they live differs.
//!
//! - `memory`: nothing outlives the process.
//! - `sqlite://PATH`: one local file, created if missing. `sqlite:///abs/path`
//!   is absolute, `sqlite://rel/path` is relative to the working directory.
//! - `postgres://…` or `postgresql://…`: tables in the `oss_verdict` schema,
//!   so an existing database can host them beside its own.

use crate::{FactStore, MemStore, PgFactStore, PgStore, SqliteStore, Store};
use sqlx::migrate::MigrateError;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Why a store could not be opened, in words for the person who chose it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    /// Nothing answered in time. Retrying may work.
    #[error("nothing answers at {0}")]
    Unreachable(String),
    /// Another process holds the store. Retrying may work.
    #[error("{0} is busy: another process holds it")]
    Busy(String),
    /// It answered, but cannot be used as given: fix the URL, the path or
    /// the database.
    #[error("{at}: {reason}")]
    Refused { at: String, reason: String },
}

/// The accepted forms, for messages.
pub const FORMS: &str = "`sqlite://PATH`, `postgres://…` or `memory`";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreUrl {
    Memory,
    Sqlite(PathBuf),
    Postgres(String),
}

impl StoreUrl {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s == "memory" {
            return Ok(Self::Memory);
        }
        if let Some(path) = s.strip_prefix("sqlite://") {
            if path.is_empty() {
                return Err("`sqlite://` needs a file path".into());
            }
            if path.starts_with(":memory:") {
                return Err("an in-memory SQLite keeps nothing; use `memory`".into());
            }
            return Ok(Self::Sqlite(PathBuf::from(path)));
        }
        if s.starts_with("postgres://") || s.starts_with("postgresql://") {
            return Ok(Self::Postgres(s.to_owned()));
        }
        Err(format!("the store must be {FORMS}"))
    }

    /// Where the records live, without any password: safe to print.
    pub fn redacted(&self) -> String {
        match self {
            Self::Memory => "memory".into(),
            Self::Sqlite(p) => format!("sqlite://{}", p.display()),
            Self::Postgres(url) => redact_url(url),
        }
    }

    /// Open the store, and apply its migrations when `migrate` is set. A
    /// Postgres URL is reached once here, so an unreachable database fails now
    /// rather than on the first record.
    pub async fn open(&self, migrate: bool) -> Result<Arc<dyn Store>, OpenError> {
        Ok(self.open_with_facts(migrate).await?.0)
    }

    /// [`Self::open`], plus the store's trace facts where it keeps them: only
    /// Postgres does, in the same database.
    pub async fn open_with_facts(
        &self,
        migrate: bool,
    ) -> Result<(Arc<dyn Store>, Option<Arc<dyn FactStore>>), OpenError> {
        let at = self.redacted();
        let refused = |reason: &str| OpenError::Refused {
            at: at.clone(),
            reason: reason.into(),
        };
        let schema = |e: MigrateError| match e {
            MigrateError::VersionMissing(v) => refused(&format!(
                "it was set up by a newer oss-verdict (migration {v}); upgrade this one"
            )),
            MigrateError::Execute(e) => {
                refused(&format!("its tables could not be set up ({})", reason(&e)))
            }
            _ => refused("its tables could not be set up"),
        };
        match self {
            Self::Memory => Ok((Arc::new(MemStore::new()), None)),
            Self::Sqlite(path) => {
                let s = SqliteStore::open(path).await.map_err(|e| {
                    let busy = e
                        .as_database_error()
                        .and_then(|db| db.code())
                        .and_then(|c| c.parse::<i64>().ok())
                        .is_some_and(|c| matches!(c & 0xff, 5 | 6));
                    if busy || matches!(e, sqlx::Error::PoolTimedOut) {
                        OpenError::Busy(at.clone())
                    } else {
                        refused(&format!("the file cannot be used ({})", reason(&e)))
                    }
                })?;
                if migrate {
                    s.migrate().await.map_err(schema)?;
                }
                Ok((Arc::new(s), None))
            }
            Self::Postgres(url) => {
                let max_conns =
                    crate::pg::max_connections_from_env(crate::pg::DEFAULT_MAX_CONNECTIONS)
                        .map_err(|reason| OpenError::Refused {
                            at: at.clone(),
                            reason,
                        })?;
                let opts =
                    crate::pg::parse_connect_options(url).map_err(|e| refused(&reason(&e)))?;
                let pool = crate::pg::pg_pool_options(max_conns, Duration::from_secs(5))
                    .connect_with(opts)
                    .await
                    .map_err(|e| match &e {
                        sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut => {
                            OpenError::Unreachable(at.clone())
                        }
                        _ => refused(&reason(&e)),
                    })?;
                if migrate {
                    crate::pg::migrate_pool(&pool).await.map_err(schema)?;
                }
                Ok((
                    Arc::new(PgStore::from_pool(pool.clone())),
                    Some(Arc::new(PgFactStore::from_pool(pool))),
                ))
            }
        }
    }
}

/// A short reason in plain words, never the driver's own message, which can
/// echo the URL.
fn reason(e: &sqlx::Error) -> String {
    match e {
        sqlx::Error::Configuration(_) => "the URL is not valid".into(),
        sqlx::Error::Tls(_) => "the TLS connection failed".into(),
        sqlx::Error::Io(io) => format!("{}", io.kind()),
        sqlx::Error::Database(db) => match db.code().as_deref().unwrap_or_default() {
            "28P01" | "28000" => "the user or password was refused".into(),
            "3D000" => "the database does not exist".into(),
            "42501" => "the user may not create the oss_verdict schema".into(),
            "53300" => "the database has no free connections".into(),
            // SQLite: SQLITE_CANTOPEN, SQLITE_READONLY, SQLITE_NOTADB, SQLITE_PERM.
            code => match code.parse::<i64>().map(|c| c & 0xff) {
                Ok(14) => "it cannot be opened or created".into(),
                Ok(8) | Ok(3) => "it is read-only".into(),
                Ok(26) => "it is not a SQLite database".into(),
                _ => "it refused the connection".into(),
            },
        },
        _ => "it refused the connection".into(),
    }
}

/// A URL safe to print: no password, query or fragment, which can all carry
/// secrets. A URL that does not parse shows only its scheme.
pub fn redact_url(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) => {
            let _ = u.set_password(None);
            u.set_query(None);
            u.set_fragment(None);
            u.to_string()
        }
        Err(_) => match url.split_once("://") {
            Some((scheme, _))
                if !scheme.is_empty()
                    && scheme
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) =>
            {
                format!("{scheme}://…")
            }
            _ => "the given URL".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_form_and_refuses_the_rest() {
        assert_eq!(StoreUrl::parse("memory"), Ok(StoreUrl::Memory));
        assert_eq!(
            StoreUrl::parse("sqlite:///tmp/v.db"),
            Ok(StoreUrl::Sqlite("/tmp/v.db".into()))
        );
        assert_eq!(
            StoreUrl::parse("sqlite://v.db"),
            Ok(StoreUrl::Sqlite("v.db".into()))
        );
        for pg in ["postgres://u:p@h/db", "postgresql://h/db"] {
            assert!(matches!(StoreUrl::parse(pg), Ok(StoreUrl::Postgres(_))));
        }
        for bad in [
            "",
            "sqlite://",
            "sqlite://:memory:",
            "mysql://h/db",
            "/tmp/v.db",
            "sqlite:v.db",
        ] {
            assert!(StoreUrl::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn printing_never_shows_a_password() {
        for (url, shown) in [
            (
                "postgres://app:s3cret@db.local:5432/app?password=s3cret",
                "postgres://app@db.local:5432/app",
            ),
            ("postgres://app:sec/ret@db.local/app", "postgres://…"),
            (
                "postgresql:///app?host=/tmp&password=s3cret",
                "postgresql:///app",
            ),
            ("http://user:s3cret@host:8080/", "http://user@host:8080/"),
            ("postgres://db.local/app#s3cret", "postgres://db.local/app"),
            ("not a url s3cret", "the given URL"),
        ] {
            assert_eq!(redact_url(url), shown, "{url}");
        }
    }

    #[tokio::test]
    async fn missing_sslrootcert_is_refused_as_tls_not_unreachable() {
        let url = StoreUrl::parse(
            "postgresql://verdict@127.0.0.1:1/studio?sslmode=verify-full&sslrootcert=/nonexistent/ca.crt",
        )
        .unwrap();
        match url.open(false).await {
            Err(OpenError::Refused { reason, .. }) => {
                assert_eq!(reason, "the TLS connection failed");
            }
            other => panic!("expected TLS refusal, got {:?}", other.map(|_| ())),
        }
    }

    #[tokio::test]
    async fn memory_store_reports_current_migration_version() {
        let store = StoreUrl::Memory.open(true).await.unwrap();
        assert_eq!(store.migration_version().await.unwrap(), Some(12));
    }
}
