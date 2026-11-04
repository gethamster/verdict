# Frozen contract tests

These tests pin oss-verdict's core behavior. They change only with the maintainer's approval. `scripts/verify-contract.sh` checks every file here against `MANIFEST.sha256`, and CI fails on any drift; after an approved change, the maintainer regenerates the manifest with `scripts/verify-contract.sh --update`.

| File | What it pins | Needs |
|---|---|---|
| `tests/c1_health.rs` | `/health`: 200 with the store up, the 503 envelope with it down | nothing |
| `tests/c2_digest.rs` | the contract digest: SHA-256 over canonical JSON | nothing |
| `tests/c3_freeze_idempotency.rs` | freezing is idempotent: 202, 200 on replay, 409 on a changed body, 503 with the store down | nothing |
| `tests/c4_immutability.rs` | contracts are insert-only | Postgres |
| `tests/c5_migrations.rs` | migrations apply from empty, are idempotent and end at the latest version | Postgres |
| `tests/c6_fixtures.rs` | the telemetry fixtures follow the attribute schema; the collector round trip is not written here yet | nothing; the round trip needs the local stack |
| `tests/c7_obligation_digest.rs` | obligations join the digest additively, canonically and strictly | nothing |
| `tests/c8_verdict_rules.rs` | the four obligation states | nothing |
| `tests/c9_gate_logic.rs` | how obligation states compose into a decision | nothing |
| `tests/c10_verdict_immutability.rs` | attempts, artifacts, evidence and verdicts are insert-only, and evidence cannot carry a decision | Postgres |
| `tests/c11_freeze_obligations.rs` | freezing carries obligations and refuses duplicate ids | nothing |

Run everything except the collector round trip, with `#[sqlx::test]` creating a throwaway database per test:

```sh
DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres \
  cargo test -p oss-verdict-contract -- --include-ignored --skip fixture_round_trip_through_collector
```

The manifest lives in this repository, so it catches accidental drift but cannot stop a change committed together with a regenerated manifest. Review every change under `contract/`.
