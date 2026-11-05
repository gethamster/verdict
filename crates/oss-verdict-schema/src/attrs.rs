//! Span, event and attribute names oss-verdict reads from OpenTelemetry data.
//!
//! Model and tool calls use the OTel GenAI semantic conventions ([`gen_ai`]).
//! Everything GenAI does not cover uses oss-verdict's own `verdict.*`
//! namespace ([`verdict`]); every name there is optional. The names in
//! [`local`] are unprefixed for now and may gain a prefix; readers should treat
//! that as a possible rename.
//!
//! All attribute values are read as strings, because the OTel Collector's
//! ClickHouse exporter stores attributes in a `Map(String, String)`. An array
//! attribute arrives as a JSON string, for example `verdict.shims` as
//! `["shim_a","shim_b"]`.

/// Span names. A thread contains runs, a run contains steps, and model calls,
/// tool calls and checks hang off steps.
pub mod span {
    /// One unit of work, end to end.
    pub const THREAD: &str = "verdict.thread";
    /// One agent run within a thread.
    pub const RUN: &str = "verdict.run";
    /// One step within a run.
    pub const STEP: &str = "verdict.step";
    /// One check run against a contract.
    pub const CHECK: &str = "verdict.check";
    /// GenAI model-call span name prefix: `chat {model}`.
    pub const CHAT_PREFIX: &str = "chat ";
    /// GenAI tool-call span name prefix: `execute_tool {name}`.
    pub const EXECUTE_TOOL_PREFIX: &str = "execute_tool ";
}

/// Semantic event names. They arrive as span events, in the `Events.*` nested
/// columns of `otel_traces`.
pub mod event {
    /// A person was asked something, answered, or sent a message mid-run.
    pub const INTERRUPTION: &str = "verdict.interruption";
    /// Work was accepted at a head commit against a frozen contract.
    pub const ACCEPTANCE: &str = "verdict.acceptance";
    /// Accepted work was corrected; carries what it cites.
    pub const CORRECTION: &str = "verdict.correction";
    /// An eval contract was frozen.
    pub const CONTRACT_FROZEN: &str = "verdict.contract.frozen";
    /// A shim configuration was applied for a model.
    pub const SHIM_CONFIG_APPLIED: &str = "verdict.shim_config.applied";
}

/// `verdict.*` attributes and the shared ids records carry.
pub mod verdict {
    /// String. The thread a span belongs to. Optional; harnesses that emit `verdict.*` attributes set it on every span.
    pub const THREAD_ID: &str = "verdict.thread.id";
    /// String. The run a span belongs to. Optional; harnesses that emit `verdict.*` attributes set it on every span.
    pub const RUN_ID: &str = "verdict.run.id";
    /// String. The step a span belongs to. Optional; harnesses that emit `verdict.*` attributes set it on every span.
    pub const STEP_ID: &str = "verdict.step.id";
    /// String, for example `delivery`. Optional; harnesses that emit `verdict.*` attributes set it on every span.
    pub const AGENT_ROLE: &str = "verdict.agent.role";
    /// String. The harness configuration version in force. Optional; harnesses that emit `verdict.*` attributes set it on every span.
    pub const HARNESS_CONFIG_VERSION: &str = "verdict.harness.config_version";
    /// Sorted string array of active shims, stored as a JSON string. Optional;
    /// harnesses that emit `verdict.*` attributes set it on every span.
    pub const SHIMS: &str = "verdict.shims";
    /// Double. Cost of a model call in US dollars.
    pub const COST_USD: &str = "verdict.cost.usd";
    /// `estimate` or `invoice`: where [`COST_USD`] came from.
    pub const COST_SOURCE: &str = "verdict.cost.source";
    /// String. The eval contract a check ran against.
    pub const CONTRACT_ID: &str = "verdict.contract.id";
    /// String. Retries of the same logical operation share it, so a retried
    /// model call counts once. Optional; harnesses that emit `verdict.*` attributes set it on every span and event.
    pub const IDEMPOTENCY_KEY: &str = "verdict.idempotency_key";
    /// String. The team or organization; the name may change.
    pub const TEAM_ID: &str = "team.id";
    /// String. The project.
    pub const PROJECT_ID: &str = "project.id";
    /// String. The sandbox a span ran in.
    pub const OPENSHELL_SANDBOX_ID: &str = "openshell.sandbox.id";
}

/// Check-span and event attributes that are unprefixed for now.
pub mod local {
    /// String. Which check ran.
    pub const CHECK_ID: &str = "check.id";
    /// `pass`, `fail`, `error` or `skip`: the result of one check run. Not
    /// named `verdict`, which would collide with the `verdict.*` namespace.
    pub const CHECK_RESULT: &str = "check.result";
    /// Double from 0 to 1.
    pub const CONFIDENCE: &str = "confidence";
    /// Interruption type: `question`, `answer`, `mid_run_message` or `approval`.
    pub const TYPE: &str = "type";
    /// String. Groups the messages of one correction or interruption episode.
    pub const EPISODE_ID: &str = "episode.id";
    /// String. Who acted.
    pub const ACTOR: &str = "actor";
    /// String. The commit that was accepted.
    pub const HEAD_COMMIT: &str = "head_commit";
    /// String. The contract an event refers to.
    pub const CONTRACT_ID: &str = "contract.id";
    /// String. The requirement or decision a correction cites.
    pub const CITES: &str = "cites";
    /// Boolean. Whether a correction came after acceptance.
    pub const POST_ACCEPTANCE: &str = "post_acceptance";
    /// String. A frozen contract's digest.
    pub const DIGEST: &str = "digest";
    /// String. The model that wrote a frozen contract.
    pub const AUTHOR_MODEL: &str = "author_model";
    /// String. The model a shim configuration applies to.
    pub const MODEL: &str = "model";
    /// The shims in a shim configuration, as a JSON string.
    pub const SHIMS: &str = "shims";
    /// String. The configuration version applied.
    pub const CONFIG_VERSION: &str = "config_version";
    /// Integer. Input tokens of a model call, for instrumentations that do not
    /// use the GenAI usage names (Claude Code, for example).
    pub const INPUT_TOKENS: &str = "input_tokens";
    /// Integer. Output tokens of a model call, as [`INPUT_TOKENS`].
    pub const OUTPUT_TOKENS: &str = "output_tokens";
    /// Integer. Cache-read input tokens of a model call, as [`INPUT_TOKENS`].
    pub const CACHE_READ_TOKENS: &str = "cache_read_tokens";
}

/// OTel GenAI semantic convention names, pinned by
/// [`GENAI_SEMCONV_VERSION`](crate::GENAI_SEMCONV_VERSION).
pub mod gen_ai {
    pub const OPERATION_NAME: &str = "gen_ai.operation.name";
    pub const PROVIDER_NAME: &str = "gen_ai.provider.name";
    pub const REQUEST_MODEL: &str = "gen_ai.request.model";
    pub const RESPONSE_MODEL: &str = "gen_ai.response.model";
    /// Integer.
    pub const USAGE_INPUT_TOKENS: &str = "gen_ai.usage.input_tokens";
    /// Integer.
    pub const USAGE_OUTPUT_TOKENS: &str = "gen_ai.usage.output_tokens";
    /// Integer. The convention's name for cached input tokens has changed
    /// between releases; this follows the pinned version.
    pub const USAGE_CACHED_TOKENS_OPEN: &str = "gen_ai.usage.cache_read.input_tokens";
    pub const TOOL_NAME: &str = "gen_ai.tool.name";
    /// String. The conversation (session, thread) a span belongs to. Used as
    /// the thread when `verdict.thread.id` is absent, so any GenAI
    /// instrumentation groups by thread without `verdict.*` attributes.
    pub const CONVERSATION_ID: &str = "gen_ai.conversation.id";
}

/// The [`verdict`] module under its old name, kept only because the frozen
/// tests in `contract/` refer to it. New code uses [`verdict`].
#[doc(hidden)]
pub use verdict as supabuild;

/// Attributes that harnesses emitting `verdict.*` attributes set on every
/// span, which the fixtures carry. oss-verdict needs none of them to read
/// traces; the name is kept because `contract/tests` uses it.
pub const REQUIRED_ON_EVERY_SPAN: &[&str] = &[
    verdict::THREAD_ID,
    verdict::RUN_ID,
    verdict::STEP_ID,
    verdict::AGENT_ROLE,
    verdict::HARNESS_CONFIG_VERSION,
    verdict::SHIMS,
    verdict::IDEMPOTENCY_KEY,
];
