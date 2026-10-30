---
name: run-contract
description: Run and verify the frozen eval contract (D-022).
---

1. `scripts/verify-contract.sh` must print `contract OK`. If it fails, stop: the oracle has been modified.
2. `cargo test -p oss-verdict-contract` runs the pure contract tests.
3. For affected DB/stack behavior or an explicitly requested full contract run,
   reuse the existing local stack or CI and run the relevant ignored tests. Start
   `deploy/local/docker-compose.yml` only if the check needs it and no suitable
   instance is running. Do not require DB/stack checks for unrelated prose edits.
4. Report each verdict verbatim. Ignored tests that are "failing by design" are the card's remaining work.
5. Do not update frozen expectations to make an implementation pass. Contract
   changes are separately scoped work for the contract owner; this skill does not
   add an independent reviewer to ordinary contributor changes.
