# Frozen eval contract: M1 card (D-022)

These tests are the oracle for the M1 card. They were written at the plan gate, not by the implementer. **Implementers must not edit anything under `contract/`.** `scripts/verify-contract.sh` checks every file against `MANIFEST.sha256`, and CI fails on any drift. Changing the contract means a new plan-gate approval and a regenerated manifest, done by the reviewer and not in the implementing session.

| File | Plan §6 | Status in scaffold |
|---|---|---|
| `tests/c1_health.rs` | 1 | passes (MemStore) |
| `tests/c2_digest.rs` | 2 | passes (pure, includes proptest) |
| `tests/c3_freeze_idempotency.rs` | 3 | `#[ignore]`, **failing by design** (freeze returns 501) |
| `tests/c4_immutability.rs` | 4 | `#[ignore]`, needs `DATABASE_URL`, **failing by design** (PgStore insert is a stub) |
| `tests/c5_migrations.rs` | 5 | `#[ignore]`, needs `DATABASE_URL`; expected to pass |
| `tests/c6_fixtures.rs` | 6, 7 | shape tests pass; round-trip is `#[ignore]`, **failing by design** (M2 seam) |

To run the ignored tests: `DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict cargo test -p oss-verdict-contract -- --ignored`. `#[sqlx::test]` creates a throwaway database for each test.

The middleware-level idempotency semantics (202/200/409/503) are also unit-tested in `crates/oss-verdict-server/src/idempotency.rs`, and those tests pass.

OPEN: plan §7 says the bootstrap freeze stores the contract and its hashes outside the candidate checkout. The in-repo manifest is a stopgap until that mechanism exists.
