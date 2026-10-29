# Fixtures (OTLP/JSON, `ExportTraceServiceRequest`)

Follow `telemetry-otel-schema.md` (draft, 28 Oct 2026). The plan's §6 item 7 lists five fixtures:

| File | Scenario |
|---|---|
| `thread_happy.json` | thread → run → step → `chat claude-opus-5.5` (tokens, cost estimate) → tool → passing check → acceptance |
| `thread_interruption.json` | as happy, plus an interruption episode (question + answer, `episode.id=ep_1`) |
| `thread_correction_day3.json` | as happy, plus `supabuild.correction` 3 days later, `post_acceptance=true`, cites D-022 |
| `thread_failing_check.json` | check verdict `fail`, no acceptance |
| `thread_duplicate_retry.json` | the model-call span is sent twice with the same `supabuild.idempotency_key`; read side must count it once |

Every span and event carries `supabuild.idempotency_key`.

**OPEN attribute names:**
- `gen_ai.usage.cache_read.input_tokens`: the cached-token name depends on the pinned semconv version.
- Unprefixed check and event attributes (`check.id`, `verdict`, `confidence`, `type`, `episode.id`, `actor`, `head_commit`, `contract.id`, `cites`, `post_acceptance`, `digest`, `author_model`) are written exactly as the telemetry page has them. Whether they get a `supabuild.` prefix is OPEN.
- `team.id` as the tenant key is unconfirmed.
- The model id `claude-opus-5.5` is illustrative.
- Who emits these spans (Adam or the OpenShell proxy) is OPEN.
