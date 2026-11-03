# oss-verdict

oss-verdict checks whether work done by AI agents stays done. It records what an agent was asked to deliver, checks the result against evidence, returns a verdict, and tracks whether the work later came back. It is written in Rust and reads OpenTelemetry traces.

> Early stage. The verdict engine, its HTTP API and the CLI work; the pull request check is **coming**.

## Why

Agents report "done", and some of that work comes back as a revert, a reopened ticket or a follow-up fix. Each return is a boomerang: corrective work on accepted delivery because something it was obliged to do was missed.

- **Boomerang Rate:** accepted items with at least one boomerang, divided by accepted items, over the latest 50 items whose observation window has closed. Items still inside their window show as pending.
- **Durable delivery rate:** 1 − Boomerang Rate.

## How it works

1. **Intent:** what someone wanted done.
2. **Obligation:** a claim that must be true when the work is finished, frozen in a contract before work starts.
3. **Attempt:** one try at the work.
4. **Artifact:** the output, identified by a digest such as a git tree hash.
5. **Evidence:** a check result about one obligation and one artifact.
6. **Verdict:** each obligation is `supported`, `contradicted`, `unknown` or `inconclusive`, and the mandatory ones decide: any contradicted rejects, any unknown or inconclusive asks for more evidence, all supported accepts.
7. **Outcome:** accepted work is watched, and a later boomerang counts against it (**coming**).

See [docs/how-it-works.md](docs/how-it-works.md) for the rules and [docs/attributes.md](docs/attributes.md) for the OTel attributes it reads.

## Try it

```sh
git clone https://github.com/gethamster/oss-verdict
cd oss-verdict
cargo run -q -p oss-verdict-cli -- demo
```

The demo freezes a one-obligation contract for a sample project, runs its check, and prints an `accept` verdict; then it breaks the sample and prints a `reject`. It needs no database, network or account, and writes nothing outside a temporary directory.

On your own project:

```sh
oss-verdict init                 # writes .oss-verdict/contract.toml
oss-verdict run --ephemeral      # run the checks, print the verdict, keep nothing
```

`.oss-verdict/contract.toml` lists checks (shell commands) and the obligations they prove:

```toml
project = "my-project"
thread = "main"
version = 1                      # bump to freeze changed obligations

[[check]]
id = "tests"
run = "cargo test"
expect = "test result: ok"       # must appear in the output for a pass

[[obligation]]
id = "tests-pass"
claim = "The test suite passes."
falsifier = "any test fails"
check = "tests"
```

A check that exits 0 (with its `expect` text present) is a pass and any other exit is a fail; a command that cannot run or times out is an error, which counts as no evidence rather than a contradiction. The artifact is the project's files: in a git work tree, the tree git would commit (untracked files included, ignored files excluded, your index untouched); elsewhere, a manifest of file hashes.

Verdicts print as Markdown; `--json` prints the stored record, and `--in-toto` prints it as an [in-toto Statement v1](docs/verdict-predicate-v1.md) about the judged files, ready to be signed. `run` exits 0 on accept, 1 on reject, 2 when more evidence is needed and 3 on an error. To keep verdicts, point the CLI at Postgres with `DATABASE_URL`, or at a running service with `--server URL`; `oss-verdict verdict show` reads them back.

## Run the service

Needs Rust and Docker.

```sh
git clone https://github.com/gethamster/oss-verdict
cd oss-verdict
cargo test
docker compose -f deploy/local/docker-compose.yml up -d   # Postgres, ClickHouse, OTel Collector
DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict \
  cargo run -p oss-verdict-server                        # applies migrations, serves on :8080
curl localhost:8080/health
```

The API:

| Method | Path | Does |
|---|---|---|
| `POST` | `/v1/contracts` | Freeze a contract with its obligations |
| `GET` | `/v1/contracts/{tenant}/{project}/{thread}/{version}` | Read a frozen contract |
| `POST` | `/v1/attempts` | Record an attempt |
| `GET` | `/v1/attempts/{tenant}/{id}` | Read an attempt |
| `POST` | `/v1/evidence` | Attach evidence to an obligation |
| `GET` | `/v1/evidence?tenant=&contract=` | List evidence |
| `POST` | `/v1/verdicts` | Issue a verdict for an artifact |
| `GET` | `/v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}` | Read a verdict |

Every write takes an `Idempotency-Key` header: the first write returns 202, a replay returns 200 and a changed body returns 409. Records are insert-only.

## OpenTelemetry

oss-verdict reads standard OTel spans and uses the [GenAI semantic conventions](https://opentelemetry.io/docs/specs/semconv/gen-ai/) for model and tool calls. If you already send GenAI spans to a tracing tool, an OTel Collector can send the same stream to oss-verdict too. There is no vendor integration or endorsement.

## How it differs from trace and eval tools

Trace tools show what happened in a run, and eval tools score an output. oss-verdict ties each verdict to one artifact, allows `unknown` as an answer, and counts later boomerangs against the delivery.

## Layout

- `crates/oss-verdict-schema`: attribute names, digests and the verdict rules, no I/O
- `crates/oss-verdict-store`: Postgres state and the ClickHouse trace reader
- `crates/oss-verdict-server`: HTTP service
- `crates/oss-verdict-cli`: the `oss-verdict` command line
- `crates/oss-verdict-client`: client library
- `contract/`: frozen tests the implementation is checked against

## Contributing

Issues and pull requests are welcome. Run `cargo test` and `scripts/verify-contract.sh` before opening a pull request. Files under `contract/` change only with maintainer approval.

## License

Apache License 2.0 with the Commons Clause. See [LICENSE](LICENSE).
