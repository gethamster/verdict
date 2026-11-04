---
name: run-contract
description: Run and verify the frozen eval contract.
---

1. `scripts/verify-contract.sh` must print `contract OK`. If it fails, stop: the frozen contract has changed.
2. `cargo test -p oss-verdict-contract` runs the pure contract tests.
3. `docker compose -f deploy/local/docker-compose.yml up -d`, then `DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres cargo test -p oss-verdict-contract -- --include-ignored --skip fixture_round_trip_through_collector` runs every contract test, including the Postgres ones. The collector round trip is not written in `contract/` yet; `oss-verdict-store`'s `roundtrip_clickhouse` covers it.
4. Report each result verbatim.
5. Only a maintainer runs `scripts/verify-contract.sh --update`, after approving a contract change.
