# Attributes

The OTel attributes the trace reader in `oss-verdict-store` understands. It is not wired up yet: no command or server route reads traces. Values are read as strings, the way the OTel Collector's ClickHouse exporter stores them; array values arrive as JSON strings. Names and meanings are documented in [`crates/oss-verdict-schema/src/attrs.rs`](../crates/oss-verdict-schema/src/attrs.rs), which is the source of truth.

## On every span

| Attribute | Type |
|---|---|
| `supabuild.thread.id` | string |
| `supabuild.run.id` | string |
| `supabuild.step.id` | string |
| `supabuild.agent.role` | string |
| `supabuild.harness.config_version` | string |
| `supabuild.shims` | string array (JSON string) |
| `supabuild.idempotency_key` | string, also on every event |

## Model calls (`chat {model}` spans)

GenAI semantic conventions, version pinned in `oss-verdict-schema`:

| Attribute | Type | Required |
|---|---|---|
| `gen_ai.request.model`, `gen_ai.response.model` | string | one of them, or the span name |
| `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens` | integer | optional |
| `gen_ai.usage.cache_read.input_tokens` | integer | optional |
| `supabuild.cost.usd` | double | optional |
| `supabuild.cost.source` | `estimate` or `invoice` | optional |

## Checks (`supabuild.check` spans)

| Attribute | Type |
|---|---|
| `supabuild.contract.id` | string |
| `check.id` | string |
| `verdict` | `pass`, `fail`, `error` or `skip` |
| `confidence` | double from 0 to 1 |

## Events

`supabuild.interruption`, `supabuild.acceptance`, `supabuild.correction`, `supabuild.contract.frozen` and `supabuild.shim_config.applied`, sent as span events. Their attributes are listed in `attrs.rs`. The unprefixed names (`check.id`, `verdict`, `episode.id` and others) may gain a `supabuild.` prefix.
