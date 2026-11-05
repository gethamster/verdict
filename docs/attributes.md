# Attributes

The OTel attributes oss-verdict reads from traces ([how traces are used](how-it-works.md#traces)). Standard OpenTelemetry is enough: GenAI model calls, and `gen_ai.conversation.id` as the thread. The `supabuild.*` and unprefixed names below are oss-verdict's own, all optional, for what OpenTelemetry has no convention for yet. Values are read as strings, the way the OTel Collector's ClickHouse exporter stores them; array values arrive as JSON strings. Names and meanings are documented in [`crates/oss-verdict-schema/src/attrs.rs`](../crates/oss-verdict-schema/src/attrs.rs), which is the source of truth.

## Thread, run and retry key (any span)

| Attribute | Type |
|---|---|
| `gen_ai.conversation.id` | string: the thread (OpenTelemetry GenAI convention) |
| `supabuild.thread.id` | string: the thread, ahead of `gen_ai.conversation.id` when both are set |
| `supabuild.run.id` | string, stored but not summarized |
| `supabuild.step.id` | string, stored but not summarized |
| `supabuild.agent.role` | string, stored but not summarized |
| `supabuild.harness.config_version` | string, stored but not summarized |
| `supabuild.shims` | string array (JSON string), stored but not summarized |
| `supabuild.idempotency_key` | string, also on every event |

## Model calls

A span whose `gen_ai.operation.name` is `chat`, `text_completion` or `generate_content`, or, with no operation name, a span named `chat {model}`.

GenAI semantic conventions, version pinned in `oss-verdict-schema`:

| Attribute | Type | Required |
|---|---|---|
| `gen_ai.request.model`, `gen_ai.response.model` | string | one of them, or the span name |
| `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens` | integer | optional |
| `gen_ai.usage.cache_read.input_tokens` | integer | optional |
| `supabuild.cost.usd` | double | optional |
| `supabuild.cost.source` | `estimate` or `invoice` | optional |

## Checks (any span with `check.id`, normally `supabuild.check`)

| Attribute | Type |
|---|---|
| `supabuild.contract.id` (or `contract.id`) | string |
| `check.id` | string |
| `verdict` | `pass`, `fail`, `error` or `skip` |
| `confidence` | double from 0 to 1 |

## Events

`supabuild.interruption`, `supabuild.acceptance`, `supabuild.correction`, `supabuild.contract.frozen` and `supabuild.shim_config.applied`, sent as span events. Their attributes are listed in `attrs.rs`. The unprefixed names (`check.id`, `verdict`, `episode.id` and others) may gain a `supabuild.` prefix.

A `supabuild.correction` with `post_acceptance` set to `true` (a boolean, or the string `true`; anything else means no) becomes a [boomerang](how-it-works.md#outcomes-and-the-boomerang-rate) on the accepted work its thread produced, citing its optional `cites`.
