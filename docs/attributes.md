# Attributes

The OTel attributes oss-verdict reads from traces ([how traces are used](how-it-works.md#traces)). Standard OpenTelemetry is enough: GenAI model calls, and `gen_ai.conversation.id` as the thread. The `verdict.*` and unprefixed names below are oss-verdict's own, all optional, for what OpenTelemetry has no convention for yet. Values are read as strings, the way the OTel Collector's ClickHouse exporter stores them; array values arrive as JSON strings. Names and meanings are documented in [`crates/oss-verdict-schema/src/attrs.rs`](../crates/oss-verdict-schema/src/attrs.rs), which is the source of truth.

## Thread, run and retry key (any span)

| Attribute | Type |
|---|---|
| `gen_ai.conversation.id` | string: the thread (OpenTelemetry GenAI convention) |
| `verdict.thread.id` | string: the thread, ahead of `gen_ai.conversation.id` when both are set |
| `verdict.run.id` | string, stored but not summarized |
| `verdict.step.id` | string, stored but not summarized |
| `verdict.agent.role` | string, stored but not summarized |
| `verdict.harness.config_version` | string, stored but not summarized |
| `verdict.shims` | string array (JSON string), stored but not summarized |
| `verdict.idempotency_key` | string, also on every event |

## Model calls

A span whose `gen_ai.operation.name` is `chat`, `text_completion` or `generate_content`. A span with no operation name is a model call when it is named `chat {model}` or carries `gen_ai.request.model`, as Claude Code's `claude_code.llm_request` does.

GenAI semantic conventions, version pinned in `oss-verdict-schema`:

| Attribute | Type | Required |
|---|---|---|
| `gen_ai.request.model`, `gen_ai.response.model` | string | one of them, or the span name |
| `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens` | integer | optional |
| `gen_ai.usage.cache_read.input_tokens` | integer | optional |
| `input_tokens`, `output_tokens`, `cache_read_tokens` | integer | optional; read when the `gen_ai.usage.*` names are absent (Claude Code uses these) |
| `verdict.cost.usd` | double | optional |
| `verdict.cost.source` | `estimate` or `invoice` | optional |

## Checks (any span with `check.id`, normally `verdict.check`)

| Attribute | Type |
|---|---|
| `verdict.contract.id` (or `contract.id`) | string |
| `check.id` | string |
| `check.result` | `pass`, `fail`, `error` or `skip` |
| `confidence` | double from 0 to 1 |

## Events

`verdict.interruption`, `verdict.acceptance`, `verdict.correction`, `verdict.contract.frozen` and `verdict.shim_config.applied`, sent as span events. Their attributes are listed in `attrs.rs`. The unprefixed names (`check.id`, `check.result`, `episode.id` and others) may gain a `verdict.` prefix.

A `verdict.correction` with `post_acceptance` set to `true` (a boolean, or the string `true`; anything else means no) becomes a [boomerang](how-it-works.md#outcomes-and-the-boomerang-rate) on the accepted work its thread produced, citing its optional `cites`.
