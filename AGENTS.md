# oss-verdict

Read and apply the [shared contributor guide](.agents/oss-delivery/AGENTS.md)
from [oss-delivery](https://github.com/gethamster/oss-delivery), pinned at
`1fa9eb4630de5885ae521d6af3b080245a3e9965` in [.agents/oss-delivery/lock.json](.agents/oss-delivery/lock.json).
The complete pack is available locally in `.agents/skills/`; `.claude/skills/`
contains regular-file entrypoints to the same instructions.

Always apply [verified-delivery](.agents/skills/verified-delivery/SKILL.md) and
[workspace-cleanup](.agents/skills/workspace-cleanup/SKILL.md). Solve the requested
problem, use proportionate proof, run relevant existing staging smoke/evals,
and ship once the outcome and actual repository gates pass. Reuse valid evidence.
Temporary repro tests may be removed when they add no continuing value. Do not
add coverage quotas, mandatory test-first work, independent review, full-suite
reruns, or another approval round by default. Carry existing user authorization
through delivery; ask only for a genuinely missing decision or permission.

These notes and nested contributor files add repository facts and affected
commands, not extra process gates. Product authorization and data boundaries
remain part of correct behavior. Runtime-agent instructions describe agents
running inside the product and do not override this contributor workflow.
Update shared guidance in oss-delivery, then sync the pinned copy; do not fork
its managed files locally.

## Repository scope

Verdict records threads, measures team metrics, and checks work against its
frozen product eval contract. Other components are accessed through supported
interfaces; their code and data remain in their owning repositories.

## Stack conventions
- Rust 2021 and a Cargo workspace (`rust-toolchain.toml` pins 1.85.1).
- axum 0.8 serves HTTP. Errors use the envelope `{"error":{"code","message","request_id"}}`. Logs go through `tracing`.
- Postgres via sqlx 0.8 holds the service's **own** tables, in its own database and schema `oss_verdict`, never System's. Migrations are numbered `crates/oss-verdict-store/migrations/NNNN_name.sql` and are append-only: never edit a merged migration.
- ClickHouse holds **raw OTel only** (`otel_traces` and `otel_logs`, written by the OTel Collector clickhouse exporter v0.164.1). The service only reads it, through `OtelReader`.
- Writes take `Idempotency-Key`: 202 on the first write, 200 on replay, 409 on a changed body, 503 when the store is down. No response bodies are stored.
- Use the supported oss-system interfaces; preserve existing protocol compatibility.

## Layout
`crates/oss-verdict-schema` is pure: attribute names, the semconv pin, and the JCS plus SHA-256 digest. `crates/oss-verdict-store` has the Store trait, PgStore, MemStore and OtelReader. `crates/oss-verdict-server` is the axum app. `crates/oss-verdict-client` is a typed stub. `contract/` holds the frozen tests. `fixtures/` holds OTLP JSON. `deploy/local/` is the compose stack.

## Relevant checks

Use focused crate or contract checks for the affected behavior.
[CI](.github/workflows/ci.yml) defines existing Rust, contract-integrity, migration,
and rename checks. `scripts/verify-contract.sh` verifies the frozen contract
hashes; `cargo test -p oss-verdict-contract` exercises its pure checks. Run the
DB-backed checks when their behavior is affected and use the existing local
stack or CI. Do not start a stack or rerun the complete suite for prose edits.
Guidance-only changes publish by merge, without a new service release.

## Boundaries
- **Do not edit `contract/`** (D-022). It is the oracle and was frozen at the plan gate. CI verifies the hashes. If a contract test looks wrong, stop and raise it. Don't change it.
- Carry the user's existing authorization through scoped commits, PRs, and delivery.
  Messaging other people still requires explicit authorization. Never commit tokens or credentials.
- Use design docs and evals only. Don't feed agents any legacy Studio or Horde V2 code (D-026).
- No changes to Adam, OpenShell or Signals from this repo.
- Don't implement beyond the card. Mark unknowns **OPEN** rather than guessing.

## Decisions in force
- **D-010:** no vector DB.
- **D-022:** the frozen product eval contract is an independent acceptance oracle.
  Do not edit it to make an implementation pass. This is not a requirement for a
  separate contributor reviewer on every change; running existing checks is allowed.
- **D-026:** no legacy Studio or Horde V2 code goes to agents.
- **D-032:** the repo is private under gethamster.
- **D-040:** no Langfuse dependency. Langfuse may at most be an optional viewer.
- **Storage:** Postgres for the service's own tables, ClickHouse only for raw OTel.

## Vocabulary
- Say "plumbing and team orchestration". Never say "infrastructure".
- The benchmarks are written **Intent-Bench** and **Efficiency-Bench**, with the hyphen.

## Models

Honor the model selected for the contributor task. Do not add a fixed
implementer/reviewer model chain or another review round by default.

## Agent skills
See `.agent/README.md`. Skills: `add-migration`, `add-fixture`, `run-contract`, `otel-attribute-change`.
