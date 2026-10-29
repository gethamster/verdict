---
name: add-fixture
description: Add an OTLP JSON fixture that follows telemetry-otel-schema.md.
---

1. Copy `fixtures/thread_happy.json`. Keep the hierarchy thread → run → step → `chat {model}` / `execute_tool {name}` / `supabuild.check`.
2. Every span carries `REQUIRED_ON_EVERY_SPAN` (`oss-verdict-schema::attrs`). Every span and event carries `supabuild.idempotency_key`.
3. Use the constants in `attrs.rs` for names. List any OPEN name in `fixtures/README.md`.
4. New fixtures that the contract needs are added at the plan gate, under the manifest, not by the implementer.
