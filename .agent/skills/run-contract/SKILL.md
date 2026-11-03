---
name: run-contract
description: Run and verify the frozen eval contract.
---

1. `scripts/verify-contract.sh` must print `contract OK`. If it fails, stop: the oracle has been modified.
2. `cargo test -p oss-verdict-contract` runs the pure contract tests.
3. `docker compose -f deploy/local/docker-compose.yml up -d`, then `DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict cargo test -p oss-verdict-contract -- --ignored` runs the Postgres tests. `c6_fixtures` is expected to fail until its round trip is implemented.
4. Report each result verbatim.
5. Only a maintainer runs `scripts/verify-contract.sh --update`, after approving a contract change.
