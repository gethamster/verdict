---
name: add-fixture
description: Add an OTLP JSON fixture that follows the attribute set in attrs.rs.
---

1. Copy `fixtures/thread_happy.json`. Keep the hierarchy thread → run → step → `chat {model}` / `execute_tool {name}` / `supabuild.check`.
2. Every span carries `REQUIRED_ON_EVERY_SPAN` (`oss-verdict-schema::attrs`). Every span and event carries `supabuild.idempotency_key`.
3. Use the constants in `attrs.rs` for names, and describe the scenario in `fixtures/README.md`.
4. A fixture the frozen contract depends on is added with the contract change, under the manifest, not by the implementer.
