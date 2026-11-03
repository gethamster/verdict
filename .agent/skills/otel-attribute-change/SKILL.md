---
name: otel-attribute-change
description: Change, add or rename a supabuild.* or gen_ai.* attribute.
---

1. Edit `crates/oss-verdict-schema/src/attrs.rs`, with a rustdoc line giving the meaning and type. Keep the old name as a mapped alias if data already exists (GenAI semconv is experimental; check `GENAI_SEMCONV_VERSION`).
2. Update the fixtures, `fixtures/README.md` and `docs/attributes.md`.
3. A new or renamed `supabuild.*` name is a change to what emitters send. Propose it to the maintainers; don't ship it unilaterally.
