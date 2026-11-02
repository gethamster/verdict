//! Shared schema for oss-verdict: attribute names, semconv pin and the
//! eval-contract digest. Pure; no I/O. Other implementations can depend on
//! this crate alone to stay compatible.

pub mod attrs;
pub mod digest;
pub mod jcs;
pub mod obligation;
pub mod verdict;

/// OpenTelemetry GenAI semantic-conventions version this schema is written
/// against. GenAI conventions are experimental upstream; renames must be
/// mapped here. OPEN: exact pinned version to be confirmed with Andrew/Max.
pub const GENAI_SEMCONV_VERSION: &str = "1.37.0";
