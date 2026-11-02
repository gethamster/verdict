# Proposal: the `supabuild.*` span/event attribute set

Status: **proposal**, M2. Markdown only. Nothing here has been sent to anyone;
the `.agent/skills/otel-attribute-change` rule is that proposed `supabuild.*`
names go to Andrew and Max as a reviewed proposal via Supabuild, not direct.
Every unsettled point is marked **OPEN**.

This writes down the attributes oss-verdict reads off OTel spans and events so
emitters (Adam, and the OpenShell relay that stamps `openshell.sandbox.id`) and
this service agree on one shape. It extends `crates/oss-verdict-schema/src/attrs.rs`,
which is the executable version of this page. Names are OTel GenAI semantic
conventions where they apply, plus a `supabuild.*` namespace for what GenAI does
not cover.

Some entries below were **verified by running the local stack** (native Postgres
+ ClickHouse 26.11 + otelcol-contrib v0.164.0, clickhouse exporter) in M2; those
are called out. The rest are proposals.

## 1. Identity and hierarchy (on every span)

| Attribute | Type | Meaning |
|---|---|---|
| `supabuild.thread.id` | string | The unit of work (a thread, per D-093 reconciliation). |
| `supabuild.run.id` | string | One agent run within the thread. |
| `supabuild.step.id` | string | One step within the run. |
| `supabuild.agent.role` | string | e.g. `delivery`. |
| `supabuild.harness.config_version` | string | Harness/shim config in force. |
| `supabuild.shims` | string[] → JSON string | The shim set. **Verified:** the exporter stores an array attribute as a JSON string, e.g. `["shim_a","shim_b"]`, in `Map(String,String)`. Queries must parse that, not expect a native array. |
| `supabuild.idempotency_key` | string | At-least-once key; present on every span **and** every event. |
| `team.id` | string | Tenant key — **OPEN**, see §5. |
| `project.id` | string | Project scope. |

Span names follow GenAI: `chat {model}` for a model call, `execute_tool {name}`
for a tool call; plus `supabuild.thread` / `.run` / `.step` / `.check`.

## 2. Model-call attributes (`chat {model}` spans)

GenAI semconv, pinned by `oss_verdict_schema::GENAI_SEMCONV_VERSION` (currently
`1.37.0`, **OPEN** until confirmed with Andrew/Max):

`gen_ai.operation.name`, `gen_ai.provider.name`, `gen_ai.request.model`,
`gen_ai.response.model`, `gen_ai.usage.input_tokens`,
`gen_ai.usage.output_tokens`, `gen_ai.tool.name`.

Plus `supabuild.cost.usd` (double) and `supabuild.cost.source`
(`estimate | invoice`) — cost is downstream and estimated for subscription
usage, so it is a `supabuild.*` extension, not GenAI.

### Cached-token name — **OPEN**

The fixtures and schema use `gen_ai.usage.cache_read.input_tokens`
(`attrs::gen_ai::USAGE_CACHED_TOKENS_OPEN`). The exact GenAI name depends on the
pinned semconv version and has moved across experimental releases. This must be
pinned together with the semconv version. Until then the schema keeps the one
name and maps on read if it is renamed. **OPEN.**

## 3. Semantic events

Emitted today as **span events** (**verified:** they land in the `Events.Name` /
`Events.Attributes` nested arrays of `otel_traces`; there is no `EventName`
column on traces, so a reader walks `Events.*`, it does not filter `EventName`).
Whether some are instead sent as OTLP **log records** (which would carry
`EventName` on `otel_logs`) is **OPEN** — the view/read path must match whatever
emitters actually send.

Event names: `supabuild.interruption`, `supabuild.acceptance`,
`supabuild.correction`, `supabuild.contract.frozen`,
`supabuild.shim_config.applied`.

Event attributes seen in fixtures (unprefixed today): `type`, `episode.id`,
`actor`, `head_commit`, `contract.id`, `cites`, `post_acceptance`, `digest`,
`author_model`. **OPEN:** whether these get a `supabuild.` prefix. Recommendation
is to prefix the ones that are supabuild concepts (`supabuild.episode.id`,
`supabuild.actor`, …) and leave genuinely shared ids alone, but this is a team
decision, not the implementer's.

### New: `supabuild.event.id` (event-id attribute) — **proposed**

OTel span events have **no native id**, so an at-least-once redelivery of the
same event cannot be deduplicated by identity the way a span can (trace id +
span id). The dedup layer therefore derives a stable id
(`oss_verdict_store::canon::stable_event_id`) as

```
sha256( "supabuild.event-id.v1" ‖ trace_id ‖ span_id ‖ event_name ‖ idempotency_key )
```

which is independent of array position, so the same event collapses whether it
arrives first, last, or twice.

**Proposal:** emitters SHOULD also set `supabuild.event.id` explicitly on each
semantic event. When present, the layer uses it verbatim; when absent, it falls
back to the derivation above. An explicit id lets an emitter keep a stable
identity across a payload revision (e.g. a correction that is edited) without the
revision looking like a brand-new event — the derivation alone cannot do that.
**OPEN:** adopt the attribute, and whether revisions are expected at all.

## 4. Check-span attributes (`supabuild.check`)

`supabuild.contract.id`, and (unprefixed today) `check.id`, `verdict`,
`confidence`. `supabuild.contract.id` is the prefixed form; `contract.id` also
appears on events. **OPEN:** prefix convention, same as §3.

## 5. Tenant key `team.id` — **OPEN**

Records carry both `team.id` and `project.id`. Whether `team.id` is the tenant
key — and whether it equals an oss-dashboard tenant id — is **unconfirmed**
(spec-delta 2026-10-29 §3; D-096 is about per-tenant isolation, not the key
name). The schema exposes it as `attrs::supabuild::TEAM_ID = "team.id"` and the
Postgres `span_facts.team_id` column carries it, but nothing here commits to it
being the tenant boundary. Keep both ids on every record until confirmed.
Alternative under discussion is a prefixed `supabuild.team.id`. **OPEN.**

## 6. Summary of OPEN items raised or carried here

- GenAI semconv version pin (`1.37.0` unconfirmed).
- Cached-token attribute name (`gen_ai.usage.cache_read.input_tokens`?).
- `supabuild.` prefix for `check.id`, `verdict`, `confidence`, `type`,
  `episode.id`, `actor`, `head_commit`, `contract.id`, `cites`,
  `post_acceptance`, `digest`, `author_model`.
- `supabuild.event.id` adoption (new, proposed in §3).
- `team.id` vs `supabuild.team.id` as the tenant key, and whether it is an
  oss-dashboard tenant id.
- Span events vs OTLP log records for semantic events (affects the read path).
- Array encoding of `supabuild.shims` is **settled by observation** for exporter
  v0.164.0 (JSON string), but should be pinned in the emitter contract so it
  cannot silently change.
