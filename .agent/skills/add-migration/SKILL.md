---
name: add-migration
description: Add a numbered migration for oss-verdict's own tables, in both stores.
---

1. Pick the next number: the highest in `crates/oss-verdict-store/migrations` plus one. Both stores use it.
2. Write `migrations/NNNN_short_name.sql` for Postgres (schema `oss_verdict`) and `migrations-sqlite/NNNN_short_name.sql` for SQLite, with the same tables, keys and rules. Never edit a merged migration.
3. Insert-only tables get `oss_verdict.reject_mutation()` in Postgres and `BEFORE UPDATE`/`BEFORE DELETE` triggers that `RAISE(ABORT, ...)` in SQLite.
4. Update the `Store` trait, `PgStore`, `SqliteStore` and `MemStore`, and add the new rule to `tests/conformance.rs` so every store is held to it. Do not change `contract/`; if the contract pins a version, raise it.
5. Run `cargo test --workspace`, `DATABASE_URL=postgres://... cargo test --workspace -- --ignored --skip fixture_round_trip_through_collector`, then `cargo clippy --all-targets -- -D warnings`.
