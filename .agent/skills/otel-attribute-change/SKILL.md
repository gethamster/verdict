---
name: otel-attribute-change
description: Change, add or rename a supabuild.* or gen_ai.* attribute.
---

1. Edit `crates/oss-verdict-schema/src/attrs.rs` only. Keep the old name as a mapped alias if data already exists (GenAI semconv is experimental; check `GENAI_SEMCONV_VERSION`).
2. Update the fixtures and `fixtures/README.md`. Update `docs/open-questions.md` if this settles an OPEN item.
3. Reuse approved `supabuild.*` definitions. If the change needs a new shared contract
   decision, identify the specific decision for the contract owner; do not re-ask
   for an already approved naming change or send unsolicited messages.
4. A Supabuild team-level attribute decision is handed to the decisions log owner, not written by you.
