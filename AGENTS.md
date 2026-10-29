# AGENTS.md: oss-verdict

oss-verdict is the Supabuild evals service. It does three jobs: **Record** threads, **Measure** team metrics, and **Check** work against a frozen eval contract. It is one composable, engine-agnostic piece of Supabuild's plumbing and team orchestration. Other components (Adam, OpenShell, Signals, System) are read-only from here. They meet this service on shared, open schemas: OTel GenAI conventions plus `supabuild.*` attributes.

## Stack conventions
- Rust 2021 and a Cargo workspace (`rust-toolchain.toml` pins 1.85.1).
- axum 0.8 serves HTTP. Errors use the envelope `{"error":{"code","message","request_id"}}`. Logs go through `tracing`.
- Postgres via sqlx 0.8 holds the service's **own** tables, in its own database and schema `oss_verdict`, never System's. Migrations are numbered `crates/oss-verdict-store/migrations/NNNN_name.sql` and are append-only: never edit a merged migration.
- ClickHouse holds **raw OTel only** (`otel_traces` and `otel_logs`, written by the OTel Collector clickhouse exporter v0.164.1). The service only reads it, through `OtelReader`.
- Writes take `Idempotency-Key`: 202 on the first write, 200 on replay, 409 on a changed body, 503 when the store is down. No response bodies are stored.
- Build against oss-system `main` (`ed491ec`).

## Layout
`crates/oss-verdict-schema` is pure: attribute names, the semconv pin, and the JCS plus SHA-256 digest. `crates/oss-verdict-store` has the Store trait, PgStore, MemStore and OtelReader. `crates/oss-verdict-server` is the axum app. `crates/oss-verdict-client` is a typed stub. `contract/` holds the frozen tests. `fixtures/` holds OTLP JSON. `deploy/local/` is the compose stack.

## Commands
```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
scripts/verify-contract.sh                      # contract/ matches MANIFEST.sha256
DATABASE_URL=postgres://... cargo test -- --ignored   # DB-backed tests
scripts/test-rename.sh                          # rename script on a temp copy
```

## Boundaries
- **Do not edit `contract/`** (D-022). It is the oracle and was frozen at the plan gate. CI verifies the hashes. If a contract test looks wrong, stop and raise it. Don't change it.
- No repo creation, pushes, PRs or messages to anyone without Eyal's explicit OK. Never use or store tokens or credentials.
- Use design docs and evals only. Don't feed agents any legacy Studio or Horde V2 code (D-026).
- No changes to Adam, OpenShell or Signals from this repo.
- Don't implement beyond the card. Mark unknowns **OPEN** rather than guessing.

## Decisions in force
- **D-010:** no vector DB.
- **D-022:** the eval contract is written by the frontier model at the plan gate and frozen outside the implementer's write path. The implementer can't grade itself.
- **D-026:** no legacy Studio or Horde V2 code goes to agents.
- **D-032:** the repo is private under gethamster.
- **D-040:** no Langfuse dependency. Langfuse may at most be an optional viewer.
- **Storage (Oct 29, Eyal):** Postgres for the service's own tables, ClickHouse only for raw OTel.

## Vocabulary
- Say "plumbing and team orchestration". Never say "infrastructure".
- The benchmarks are written **Intent-Bench** and **Efficiency-Bench**, with the hyphen.

## Models
- On Codex: Terra 6.1.
- On Claude:
  - Opus 5.5 implements.
  - Haiku 5.5 does mechanical work (search, browser use).
  - Sonnet 5.5 verifies after Opus, and Opus decides whether to adopt its findings.

## Agent skills
See `.agent/README.md`. Skills: `add-migration`, `add-fixture`, `run-contract`, `otel-attribute-change`.
