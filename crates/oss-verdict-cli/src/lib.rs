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

/// Everything that stops the CLI before it can report a verdict. All of these
/// exit with [`EXIT_ERROR`].
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The command, the contract file or the working tree needs a fix.
    #[error("{0}")]
    Usage(String),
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
}

pub type Result<T> = std::result::Result<T, Error>;

pub const EXIT_ACCEPT: i32 = 0;
pub const EXIT_REJECT: i32 = 1;
pub const EXIT_GATHER: i32 = 2;
pub const EXIT_ERROR: i32 = 3;

/// Process exit code for a verdict decision: 0 accept, 1 reject, 2 anything
/// that needs more evidence or a person (gather_evidence, needs_clarification,
/// blocked).
pub fn exit_code(decision: &str) -> i32 {
    match decision {
        "accept" => EXIT_ACCEPT,
        "reject" => EXIT_REJECT,
        _ => EXIT_GATHER,
    }
}
