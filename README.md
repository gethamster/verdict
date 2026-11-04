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

On your own project, install the binary (`cargo install --path crates/oss-verdict-cli` from a clone), then:

<!-- quickstart -->
```sh
oss-verdict init      # a contract whose check runs your tests
oss-verdict freeze    # before the work: from here on the contract is fixed
# ... the work happens ...
oss-verdict run       # after it: run the checks and print the verdict
oss-verdict show      # the verdict again, any time
```
<!-- /quickstart -->

`init` writes a check that runs your tests. `cargo test` and `go test` pass when a project has no tests at all, so for Rust and Go it adds a second check, listing the tests without running them, that requires at least one test.

**With a coding agent.** `oss-verdict skill` prints a skill that teaches an agent the loop: write obligations and freeze them before the work, run before saying it is done, fix the work on a reject, and add an obligation whenever a review, a bug report or a signal finds something the contract missed. Install the copy that matches your binary wherever your agent reads skills, for example `mkdir -p .claude/skills/oss-verdict && oss-verdict skill > .claude/skills/oss-verdict/SKILL.md`. The source is [skills/oss-verdict/SKILL.md](skills/oss-verdict/SKILL.md).

**Where records are kept.** By default in one SQLite file, `verdicts.db`, in your user data folder (`~/Library/Application Support/oss-verdict` on macOS, `$XDG_DATA_HOME/oss-verdict` or `~/.local/share/oss-verdict` on Linux); nothing is written into the project, and a store inside the judged files is refused. `--store` (or `$OSS_VERDICT_STORE`) picks another: `sqlite://PATH`, `postgres://…` (tables in the `oss_verdict` schema, so a project's existing database can host them) or `memory` (keep nothing). `--server` (or `$OSS_VERDICT_SERVER`) uses a running `oss-verdict-server` instead. `$DATABASE_URL` is never read. `--tenant` (or `$OSS_VERDICT_TENANT`, default `local`) names the organization.

`run` never freezes a contract, except with `--store memory` where nothing is kept, so the checks that judge the work are the ones frozen before it.

`.oss-verdict/contract.toml` lists checks (shell commands) and the obligations they prove:

```toml
project = "my-project"
thread = "main"
version = 1                      # bump, then freeze again, to change anything below

[[check]]
id = "tests"
run = "cargo test"
expect = "test result: ok"       # must appear in the output for a pass
# timeout_secs = 600             # the default

[[obligation]]
id = "tests-pass"
claim = "The test suite passes."
falsifier = "any test fails"
check = "tests"
# mandatory = true               # the default; optional obligations never block a verdict
```

Optional fields: `author` (who wrote the obligations, default `unspecified`) and `decision_refs` at the top; on an obligation, `decision_ref` (the decision it enforces; [verdicts can be looked up by it](docs/how-it-works.md#verdicts-by-decision)), `kind` and `origin` (a known name or your own, such as `security` or `review_finding`; [see how](docs/how-it-works.md#contracts-and-obligations)), `acceptance_rule`, `applicability`, `scope`, `limitations` and `required_coverage` (see [the predicate](docs/verdict-predicate-v1.md#contract)). Unknown fields are refused. Defaults never change, so the same file always freezes to the same contract.

**Checks.** A check runs as `sh -c <run>` in the project directory, in a session of its own. Exit 0, with the `expect` text in its output when one is set, is a pass, and any other exit is a fail; a crash is a fail too. A pipeline's status is its last command's, so set `expect` when an earlier stage could fail unseen. Shells differ on a script they cannot open (`sh missing.sh` exits 127 in bash but 2 in dash, which is a fail), so run scripts as commands (`./missing.sh`), which every shell reports as 127. A check that cannot start, is not found or not executable (126, 127), times out, or is stopped by SIGHUP, SIGINT, SIGKILL or SIGTERM (129, 130, 137, 143) **could not run**. The cause may be the files or the machine, so nothing about the files is recorded: fix it and run again (any check, even one behind an optional obligation, stops the run this way). When a check's shell exits, its process group is killed. Checks must not write into the files they judge; if they do, the run stops and names what changed. Outside git there are no ignore rules, so keep build output out of the project directory there.

**The artifact** is the project's files. In a git work tree it is the whole work tree, as the tree git would write with every change staged: tracked files plus untracked files that are not ignored, including `.oss-verdict/contract.toml` itself. Your index is untouched, and on a clean checkout the tree is `HEAD^{tree}`. A project directory the repository ignores, or a nested repository with uncommitted changes, is refused. Ignored files present before the checks are named in the verdict's limitations, so a verdict from a clean CI checkout has none. Elsewhere the artifact is a manifest of every file's hash.

**One verdict per contract, files and environment.** Once files have a verdict in this environment, `run` shows it and runs nothing; in another environment (`--env`, default `$OSS_VERDICT_ENV` or the OS and architecture) the same files are judged again and get their own verdict. If two runs race and the verdict did not weigh this run's own evidence, the run exits 2 and says why.

**Output and exit codes.** `--format markdown` (the default), `json` (the stored record) or `in-toto` (an [in-toto Statement v1](docs/verdict-predicate-v1.md) about the judged files, ready to be signed). `run` and `show` exit 0 on accept, 1 on reject, 2 when undecided (more evidence needed, no verdict yet, or not settled by this run), 3 on an error (including invalid arguments), and 4 when the store or service is unavailable (retry). `oss-verdict completions <shell>` prints shell completions.

## Run the service

`oss-verdict-server` serves the same API for a team or CI. `DATABASE_URL` names its store, `sqlite://PATH` or `postgres://…`; it applies migrations on start.

```sh
git clone https://github.com/gethamster/oss-verdict
cd oss-verdict
DATABASE_URL=sqlite://verdicts.db cargo run -p oss-verdict-server   # serves on :8080
curl localhost:8080/health
```

For Postgres, ClickHouse and the OpenTelemetry Collector together, start `docker compose -f deploy/local/docker-compose.yml up -d` and use `DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict`.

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
| `GET` | `/v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}/{environment_id}` | Read a verdict |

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
- `skills/oss-verdict`: the skill for agents that use oss-verdict, printed by `oss-verdict skill`

## Contributing

Issues and pull requests are welcome. Run `cargo test` and `scripts/verify-contract.sh` before opening a pull request. Files under `contract/` change only with maintainer approval.

## License

Apache License 2.0 with the Commons Clause. See [LICENSE](LICENSE).
