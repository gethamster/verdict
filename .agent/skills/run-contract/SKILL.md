---
name: run-contract
description: Run and verify the frozen eval contract (D-022).
---

1. `scripts/verify-contract.sh` must print `contract OK`. If it fails, stop: the oracle has been modified.
2. `cargo test -p oss-verdict-contract` runs the pure contract tests.
3. `docker compose -f deploy/local/docker-compose.yml up -d`, then `DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict cargo test -p oss-verdict-contract -- --ignored` runs the DB and stack tests.
4. Report each verdict verbatim. Ignored tests that are "failing by design" are the card's remaining work.
5. Only a reviewer outside the implementing session runs `--update`.
