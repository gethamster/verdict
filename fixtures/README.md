# Fixtures (OTLP/JSON `ExportTraceServiceRequest`)

Attribute names follow `crates/oss-verdict-schema/src/attrs.rs`. Every span and event carries `verdict.idempotency_key`.

| File | Scenario |
|---|---|
| `thread_happy.json` | thread → run → step → `chat claude-opus-5.5` (tokens, cost estimate) → tool → passing check → acceptance |
| `thread_interruption.json` | as happy, plus an interruption episode (question and answer, `episode.id=ep_1`) |
| `thread_correction_day3.json` | as happy, plus a `verdict.correction` three days later with `post_acceptance=true` and a `cites` value |
| `thread_failing_check.json` | a check with `check.result` `fail` and no acceptance |
| `thread_duplicate_retry.json` | the model call sent twice, as two span ids with one `verdict.idempotency_key`; it counts once |

Model ids and `cites` values are illustrative.
