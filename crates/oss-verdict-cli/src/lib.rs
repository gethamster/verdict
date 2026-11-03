//! The `oss-verdict` command line, as a library so the flow can be tested
//! without spawning processes.
//!
//! The CLI is a client of the service's HTTP API. Locally it runs that API in
//! process (in memory or over Postgres); with `--server` it talks to a running
//! instance. Either way the same idempotency, tenancy and verdict rules apply.

pub mod api;
pub mod artifact;
pub mod check;
pub mod contract;
pub mod demo;
pub mod flow;
pub mod intoto;
pub mod render;

use oss_verdict_schema::verdict::Decision;

/// Everything that stops the CLI before it can report a verdict. All of these
/// exit with [`EXIT_ERROR`].
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The command line or the contract file needs a fix.
    #[error("{0}")]
    Usage(String),
    /// Something on this machine failed: git, the filesystem, or a check that
    /// could not run. Nothing about the files under evaluation was recorded.
    #[error("{0}")]
    Local(String),
    /// The service or the store could not be reached.
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// The service refused a request.
    #[error("{what} failed with HTTP {status}: {message}")]
    Api {
        what: &'static str,
        status: u16,
        message: String,
    },
    /// The reply was not what an oss-verdict service sends.
    #[error("unexpected reply while {what}: {detail}")]
    Protocol { what: &'static str, detail: String },
}

pub type Result<T> = std::result::Result<T, Error>;

pub const EXIT_ACCEPT: i32 = 0;
pub const EXIT_REJECT: i32 = 1;
/// More evidence or a person is needed, or the files have no verdict yet.
pub const EXIT_GATHER: i32 = 2;
pub const EXIT_ERROR: i32 = 3;

/// Make a panic exit with [`EXIT_ERROR`] after it is printed, so a bug can
/// never look like a verdict.
pub fn exit_on_panic() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        std::process::exit(EXIT_ERROR);
    }));
}

/// The process exit code for a decision.
pub fn exit_code(decision: Decision) -> i32 {
    match decision {
        Decision::Accept => EXIT_ACCEPT,
        Decision::Reject => EXIT_REJECT,
        Decision::GatherEvidence | Decision::NeedsClarification | Decision::Blocked => EXIT_GATHER,
    }
}
