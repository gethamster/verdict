---
name: add-migration
description: Add a numbered Postgres migration for oss-verdict' own tables.
---

1. Pick the next number: `ls crates/oss-verdict-store/migrations`. Create `NNNN_short_name.sql`.
2. Schema `oss_verdict` only. Never touch System tables. Make it append-only: never edit a merged migration.
3. Insert-only tables get the `oss_verdict.reject_mutation()` trigger.
4. Update the `Store` trait, `PgStore`, `MemStore`, and the expected version in any test you own. Do not change `contract/`. If the contract pins a version, raise it.
5. Run the affected migration/DB checks against the existing test database or CI.
   Follow shared verified-delivery for remaining required checks; do not rerun
   unrelated ignored tests or add a new lint stage by default.
