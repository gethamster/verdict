//! Span, event and attribute names from telemetry-otel-schema.md (draft,
//! 28 Oct 2026). Names marked OPEN are not agreed upstream.

pub mod span {
    pub const THREAD: &str = "supabuild.thread";
    pub const RUN: &str = "supabuild.run";
    pub const STEP: &str = "supabuild.step";
    pub const CHECK: &str = "supabuild.check";
    /// GenAI model-call span name prefix: `chat {model}`.
    pub const CHAT_PREFIX: &str = "chat ";
    /// GenAI tool-call span name prefix: `execute_tool {name}`.
    pub const EXECUTE_TOOL_PREFIX: &str = "execute_tool ";
}

pub mod event {
    pub const INTERRUPTION: &str = "supabuild.interruption";
    pub const ACCEPTANCE: &str = "supabuild.acceptance";
    pub const CORRECTION: &str = "supabuild.correction";
    pub const CONTRACT_FROZEN: &str = "supabuild.contract.frozen";
    pub const SHIM_CONFIG_APPLIED: &str = "supabuild.shim_config.applied";
}

pub mod supabuild {
    pub const THREAD_ID: &str = "supabuild.thread.id";
    pub const RUN_ID: &str = "supabuild.run.id";
    pub const STEP_ID: &str = "supabuild.step.id";
    pub const AGENT_ROLE: &str = "supabuild.agent.role";
    pub const HARNESS_CONFIG_VERSION: &str = "supabuild.harness.config_version";
    pub const SHIMS: &str = "supabuild.shims";
    pub const COST_USD: &str = "supabuild.cost.usd";
    pub const COST_SOURCE: &str = "supabuild.cost.source";
    pub const CONTRACT_ID: &str = "supabuild.contract.id";
    pub const IDEMPOTENCY_KEY: &str = "supabuild.idempotency_key";
    /// OPEN: tenant key; `team.id` as tenant is unconfirmed.
    pub const TEAM_ID: &str = "team.id";
    pub const PROJECT_ID: &str = "project.id";
    pub const OPENSHELL_SANDBOX_ID: &str = "openshell.sandbox.id";
}

/// Check-span and event attributes, written exactly as telemetry-otel-schema.md
/// lists them (unprefixed). OPEN: whether these get a `supabuild.` prefix is
/// part of the M2 attribute proposal to Andrew/Max.
pub mod local {
    pub const CHECK_ID: &str = "check.id";
    pub const VERDICT: &str = "verdict";
    pub const CONFIDENCE: &str = "confidence";
    pub const TYPE: &str = "type";
    pub const EPISODE_ID: &str = "episode.id";
    pub const ACTOR: &str = "actor";
    pub const HEAD_COMMIT: &str = "head_commit";
    pub const CONTRACT_ID: &str = "contract.id";
    pub const CITES: &str = "cites";
    pub const POST_ACCEPTANCE: &str = "post_acceptance";
    pub const DIGEST: &str = "digest";
    pub const AUTHOR_MODEL: &str = "author_model";
    pub const MODEL: &str = "model";
    pub const SHIMS: &str = "shims";
    pub const CONFIG_VERSION: &str = "config_version";
}

pub mod gen_ai {
    pub const OPERATION_NAME: &str = "gen_ai.operation.name";
    pub const PROVIDER_NAME: &str = "gen_ai.provider.name";
    pub const REQUEST_MODEL: &str = "gen_ai.request.model";
    pub const RESPONSE_MODEL: &str = "gen_ai.response.model";
    pub const USAGE_INPUT_TOKENS: &str = "gen_ai.usage.input_tokens";
    pub const USAGE_OUTPUT_TOKENS: &str = "gen_ai.usage.output_tokens";
    /// OPEN: cached-token attribute name for the pinned semconv version.
    pub const USAGE_CACHED_TOKENS_OPEN: &str = "gen_ai.usage.cache_read.input_tokens";
    pub const TOOL_NAME: &str = "gen_ai.tool.name";
}

/// Attributes every span must carry (telemetry page, "Every span").
pub const REQUIRED_ON_EVERY_SPAN: &[&str] = &[
    supabuild::THREAD_ID,
    supabuild::RUN_ID,
    supabuild::STEP_ID,
    supabuild::AGENT_ROLE,
    supabuild::HARNESS_CONFIG_VERSION,
    supabuild::SHIMS,
    supabuild::IDEMPOTENCY_KEY,
];
