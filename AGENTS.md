# AGENTS.md: oss-verdict

## OSS source and delivery

Foundry is the canonical source and push destination for this Hamster OSS repository.
Use its accepted-main and Source review workflow. Do not push branches or tags to
GitHub, open GitHub pull requests, or repair or synchronize GitHub mirrors unless
the user explicitly requests that GitHub action. A GitHub `origin` URL or an
outdated mirror does not authorize GitHub writes.

oss-verdict freezes what "done" means for a piece of agent work as a contract, runs the checks that prove it, and records a verdict for the exact files. Its server can also follow OpenTelemetry traces (GenAI conventions, plus optional `verdict.*` attributes) from ClickHouse and summarize them per thread. It keeps its own records in a store you choose: a local SQLite file by default, or Postgres. Start with [README.md](README.md) and [docs/how-it-works.md](docs/how-it-works.md).

## Stack conventions
- Rust 2021 in a Cargo workspace; `rust-toolchain.toml` pins the toolchain.
- axum 0.8 serves HTTP. Errors use the envelope `{"error":{"code","message","request_id"}}`. Logs go through `tracing`.
- sqlx 0.8 holds the service's own tables: in Postgres in schema `oss_verdict` (`crates/oss-verdict-store/migrations/`), in SQLite in one file (`migrations-sqlite/`). Both folders share version numbers, and migrations are append-only: never edit a merged migration.
- ClickHouse holds raw OTel only (`otel_traces`, `otel_logs`, written by the OTel Collector ClickHouse exporter). The service only reads it, through `ClickHouseOtelReader`, polled by `TraceFeed`.
- Writes take `Idempotency-Key`: 202 on the first write, 200 on replay, 409 on a changed body, 503 when the store is down. Response bodies are never stored.
- All service tables are insert-only.
- Every backend passes `crates/oss-verdict-store/tests/conformance.rs`. A schema change is a new numbered migration in both `migrations/` (Postgres) and `migrations-sqlite/`, with the conformance suite extended to cover it.

## Layout
`crates/oss-verdict-schema` is pure: attribute names, the semconv pin, the JCS plus SHA-256 digest and the verdict rules. `crates/oss-verdict-store` has the `Store` trait with three backends (`MemStore`, `SqliteStore`, `PgStore`, chosen by `StoreUrl`), the fact stores, the ClickHouse reader and the `TraceFeed` that follows it. `crates/oss-verdict-server` is the axum app. `crates/oss-verdict-cli` is the `oss-verdict` binary, a thin client of that API: it runs the API in process over a local store (a SQLite file by default, or `--store`), or talks to a running service with `--server`. `crates/oss-verdict-client` is a typed stub. `contract/` holds the frozen tests. `fixtures/` holds OTLP JSON. `deploy/local/` is the local stack.

## Commands
```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
scripts/verify-contract.sh                             # contract/ matches MANIFEST.sha256
DATABASE_URL=postgres://... cargo test --workspace -- --ignored --skip fixture_round_trip_through_collector   # Postgres-backed tests
```

The contracts for past changes live in `.oss-verdict/changes/`, one folder per change with its scenario scripts beside it; the helpers they share are in `.oss-verdict/lib/`. `oss-verdict freeze --all` and then `oss-verdict run --all` judge a change against the standing contract and all of them ([change contracts](docs/cli.md#change-contracts)). A merged contract, or a file its checks list, is changed only by giving the contract a higher `version`.

Before opening a pull request, run `dagger call check`. It runs all of the above, the ClickHouse round trip and a Windows lint in containers, with nothing to install but Dagger and Docker ([how](docs/ci-and-gates.md#this-repositorys-own-checks)).

Releases are the maintainer's: don't tag or publish anything. `dagger call build --platform linux/amd64` (or `linux/arm64`, `windows/amd64`) builds a release; `release.json` is the recipe the release service reads ([how](docs/releasing.md)).

## Boundaries
- **Do not edit `contract/`.** It is the oracle the implementation is checked against, frozen before the work and verified by hash in CI. If a contract test looks wrong, stop and raise it. Changes need maintainer approval, and the maintainer regenerates the manifest.
- No pushes, pull requests or messages to anyone without the maintainer's explicit OK. Never use or store tokens or credentials.
- No changes to other services' repositories from here.
- Don't implement beyond the task. Mark unknowns **OPEN** rather than guessing.
- Keep the repository public-ready: no internal names, decision ids, proposals or process notes in code, comments or docs. `docs/` holds only pages that describe shipped behavior.

## Design rules
- No vector database.
- The eval contract is written before the work and frozen outside the implementer's write path, so the implementer cannot grade itself.
- Tracing UIs such as Langfuse may be optional viewers, never dependencies.
- SQLite or Postgres for the service's own records; ClickHouse for raw OTel only.

## Agent skills
See `.agent/README.md`. Skills: `add-migration`, `add-fixture`, `run-contract`, `otel-attribute-change`, `release`.
These are for working on this repository. `skills/oss-verdict/SKILL.md` is the skill shipped to people who use oss-verdict; the binary prints it (`oss-verdict skill`). Update it with any change to the commands, exit codes or known kinds and origins; a test checks that its contract example still freezes.
