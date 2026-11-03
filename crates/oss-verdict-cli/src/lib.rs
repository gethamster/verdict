//! The `oss-verdict` command line, as a library so the flow can be tested
//! without spawning processes.
//!
//! The CLI is a thin client of the service's HTTP API. Records are kept only
//! by a running service (`--server`); for a run that keeps nothing, the same
//! API runs in this process over an in-memory store. Either way the service's
//! own rules decide.

pub mod api;
pub mod artifact;
pub mod check;
pub mod contract;
pub mod demo;
pub mod flow;
pub mod intoto;
pub mod render;

use oss_verdict_schema::verdict::Decision;

/// Everything that stops the CLI before it can report a verdict.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The command line or the contract file needs a fix.
    #[error("{0}")]
    Usage(String),
    /// Something on this machine failed: git, the filesystem, or a check that
    /// could not run.
    #[error("{0}")]
    Local(String),
    /// The service could not be reached, or is busy with the same request.
    /// Retrying may work.
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// The service refused a request.
    #[error("{what} failed with HTTP {status} ({code}): {message}")]
    Api {
        what: &'static str,
        status: u16,
        code: String,
        message: String,
    },
    /// The reply was not what an oss-verdict service sends.
    #[error("unexpected reply while {what}: {detail}")]
    Protocol { what: &'static str, detail: String },
}

impl Error {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Unavailable(_) => EXIT_UNAVAILABLE,
            _ => EXIT_ERROR,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub const EXIT_ACCEPT: i32 = 0;
pub const EXIT_REJECT: i32 = 1;
/// Undecided: more evidence or a person is needed, the files have no verdict
/// yet, or this run did not settle the verdict it shows.
pub const EXIT_UNDECIDED: i32 = 2;
/// Something needs fixing: the command, the contract file, this machine, or
/// the service's reply.
pub const EXIT_ERROR: i32 = 3;
/// The service is unavailable; retrying may work.
pub const EXIT_UNAVAILABLE: i32 = 4;

/// Make a panic stop every running check and exit with [`EXIT_ERROR`] after
/// it is printed, so a bug can never look like a verdict.
pub fn exit_on_panic() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        check::stop_all();
        std::process::exit(EXIT_ERROR);
    }));
}

/// The process exit code for a decision.
pub fn exit_code(decision: Decision) -> i32 {
    match decision {
        Decision::Accept => EXIT_ACCEPT,
        Decision::Reject => EXIT_REJECT,
        Decision::GatherEvidence | Decision::NeedsClarification | Decision::Blocked => {
            EXIT_UNDECIDED
        }
    }
}

/// A private directory (mode 0700, a random name, created exclusively) that is
/// removed when dropped. Nothing planted in a shared temp directory can be
/// followed or reused.
pub fn private_temp_dir(prefix: &str) -> Result<tempfile::TempDir> {
    let mut b = tempfile::Builder::new();
    b.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        b.permissions(std::fs::Permissions::from_mode(0o700));
    }
    b.tempdir()
        .map_err(|e| Error::Local(format!("creating a private temporary directory: {e}")))
}
