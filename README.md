# Verdict

[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange?logo=rust)](rust-toolchain.toml)

Use Verdict to find out if the work an agent did is the work you asked for.

A coding agent can pass every test and still miss what you meant. It can also weaken a test to get a green build. With Verdict, your coordinator agent (or you) turns your intent and decisions into a frozen contract before coding starts. Each obligation has a claim, a falsifier (what would prove the claim false), and a shell check. Give the coding agent the implementation task and keep the approved checks under separate control.

After the work, Verdict runs the checks and returns a decision for the exact files. You see ACCEPT, REJECT with the obligation that failed, or UNDECIDED when more evidence is needed. You can read the failed requirement and its evidence before you open the pull request.

| Step | Command | Result |
|---|---|---|
| 1. Capture intent as a contract | `oss-verdict init` | Creates `.oss-verdict/contract.toml`. Your coordinator agent (or you) adds one obligation for each thing the task must make true. |
| 2. Freeze it before coding | `oss-verdict freeze` | Locks the contract before any code changes. Changing it requires bumping `version` and freezing again. |
| 3. Let the coding agent work | | The coding agent implements the change without writing or editing the contract it is judged against. |
| 4. Get a verdict | `oss-verdict run` | Runs the checks on the exact files and returns ACCEPT (exit 0), REJECT (exit 1), or UNDECIDED (exit 2), with the state and evidence of each obligation. |

To see the full loop on a sample project, run `oss-verdict demo`. To set up an existing project, [give this prompt to your coordinator](#for-agents).

## Highlights

- **You define "done" first.** A coordinator agent or maintainer freezes the obligations and checks before coding starts. A frozen version does not change, and every verdict names the version it used.
- **Bound to the exact files.** Each verdict records a digest of the files it covers. If a file changes, you need a new verdict.
- **No averaging.** If one mandatory obligation is contradicted, the result is REJECT, even when every other check passes. The rules are fixed and versioned.
- **Cheap to keep current.** A check can declare the `inputs` it depends on. After an unrelated change, `oss-verdict run` reuses the last pass of that check and records that it did.
- **Local by default.** One binary (`oss-verdict`) and one SQLite file, with no service to run. A team can use Postgres or a shared server.
- **Made for agents.** Ships with an agent skill, a Claude Code Stop hook, and exit codes that agents and CI can act on.
- **Standard formats.** Markdown for people, JSON for tools, and in-toto statements that you can sign.
- **Compares behavior.** [`oss-verdict compare`](docs/cli.md#compare-behavior) shows how results changed for the same inputs so you can decide which changes belong in the contract.
- **Tracks corrections from the first acceptance.** [`oss-verdict rate`](docs/cli.md#read-the-boomerang-rate) shows how much accepted work has no correction report so far. It separates clean follow-up checks from unknown results. [`oss-verdict run --fixes 12`](docs/cli.md#record-a-repair) links a repair to verdict 12. Verify the fix by reproducing the failure on the old files and running the same check on the new files.
- **Reads your OpenTelemetry traces.** Run the server on Postgres to follow any OTel Collector that writes to ClickHouse. For each thread, it shows model calls and tokens (GenAI conventions), plus optional cost, checks, and corrections.

## Install

You need Rust 1.85 or newer. Use this command to install the CLI (`oss-verdict`).

```sh
cargo install --locked --git https://github.com/gethamster/verdict oss-verdict-cli
```

If you run the service, also install the server.

```sh
cargo install --locked --git https://github.com/gethamster/verdict oss-verdict-server
```

From a local checkout of this repository, you can install with `cargo install --locked --path crates/oss-verdict-cli`.

You need a POSIX shell, and git for projects that use git. It works on macOS, Linux, WSL, and Windows (Windows needs [Git for Windows](https://gitforwindows.org) for `sh`).

## Quick start

Start with a committed project that builds. Generate the lock files first. This example uses one project contract. If the project already has change contracts, [include them in every run](#faq). If a check creates or changes a judged file, the run stops.

<!-- quickstart -->
```sh
oss-verdict init      # create .oss-verdict/contract.toml
# your coordinator agent (or you) adds one obligation per thing the task must make true
oss-verdict validate  # check the structure, then review the requirements
oss-verdict freeze    # freeze the approved contract before implementation
# ... the coding agent does the work ...
oss-verdict run       # run the checks and print the verdict
oss-verdict show      # print the verdict again any time
```
<!-- /quickstart -->

Suppose your API must return HTTP 429 on request 101. Your existing tests cover only the first 100 requests. A passing suite leaves that question open. Add a focused check to the starter contract. Here, `expect` requires the named test to pass, so a filter that selects zero tests cannot pass the check.

```toml
[[check]]
id = "rate-limit"
run = "cargo test rate_limit"
expect = "test api::tests::rate_limit_returns_429 ... ok"

[[obligation]]
id = "rate-limited"
claim = "Request 101 from the same client in one minute returns HTTP 429."
falsifier = "the 101st request in a minute gets anything but 429"
check = "rate-limit"
```

To change a frozen contract, bump its `version` and freeze again ([the contract file](docs/cli.md#the-contract-file)). `oss-verdict run` exits with one of these codes ([what to do for each](docs/cli.md#output-and-exit-codes)):

- 0: accept.
- 1: reject.
- 2: undecided.
- 3: error.
- 4: the store is unavailable.

If request 101 returns 500, the original tests can still pass. Verdict rejects the files because the mandatory `rate-limited` obligation failed. Fix the response and run the same frozen checks again.

A verdict covers the [files it judged](docs/cli.md#the-artifact). Changes to those files need a new verdict. To reuse evidence safely, declare every input the check reads. For example, if the check depends only on these paths, add `inputs` to the same check.

```toml
[[check]]
id = "rate-limit"
run = "cargo test rate_limit"
expect = "test api::tests::rate_limit_returns_429 ... ok"
inputs = ["src", "Cargo.toml", "Cargo.lock"]
```

Verdict can reuse a previous pass while those inputs stay the same. `oss-verdict show --checks` previews the next run. Omit `inputs` when you cannot list every dependency. See [inputs and reuse](docs/cli.md#inputs-and-reuse).

## FAQ

### Do I need one TOML file per pull request?

No. Start with one project contract at `.oss-verdict/contract.toml`. Reuse it for each pull request. If only the code changes, run the same checks on the new files. If a requirement or a check changes, keep the same `thread`, increase `version`, review the change, and freeze it before implementation.

### How do I start with an existing app?

Run `oss-verdict init` once if the contract is missing. Check the test command it selects. Run that command and confirm that the tests you expect actually run. The starter covers the test suite. Your coordinator adds the behavior that matters for this task. Start with one risk, such as the response to request 101. You can add other requirements as you discover them.

### When should I add a separate contract?

Use a [change contract](docs/cli.md#change-contracts) when you need a separate history or when several teams work in parallel. Give it its own `thread` and save it as `.oss-verdict/changes/<name>/contract.toml`. Later runs with `--all` include it. Use this option for a check you intend to keep.

| What you want to do | Command |
|---|---|
| Check the structure of every contract | `oss-verdict validate --all` |
| Freeze the approved contracts | `oss-verdict freeze --all` |
| Check the files against all contracts | `oss-verdict run --all --brief` |
| Read all decisions without a new run | `oss-verdict show --all` |
| Read one result as JSON | `oss-verdict status --contract FILE --json` |

Plain `run`, `show`, and `status` select only the project contract. It can pass while a change contract fails. For a merge gate, see [how to keep checks from the base revision](docs/ci-and-gates.md#a-gate-over-every-contract).

### Who writes the contract? What goes into Git?

The coordinator drafts the requirements. You approve them. The coding agent implements the change. Commit the contract, `.oss-verdict/.gitignore`, and any check scripts. List those scripts in the check’s `files` so Verdict freezes their contents. Keep the local database out of Git. A trusted runner must control the approved checks and evidence for an [independent merge decision](docs/ci-and-gates.md#how-a-gates-verdicts-are-made).

## With Claude Code and other agents

Run `oss-verdict skill` to read the instructions for the installed binary. For Claude Code, save them as a project skill. Refresh the copy after each upgrade.

```sh
mkdir -p .claude/skills/oss-verdict
oss-verdict skill > .claude/skills/oss-verdict/SKILL.md
```

For Codex, add the workflow to the project’s `AGENTS.md`. Other agents can read the same skill. The optional [Claude Code Stop hook](docs/coding-agents.md#a-stop-hook) sends a failed check back to the agent once. See [the agent guide](docs/coding-agents.md) for setup and permissions.

## For agents

Give this prompt to your coordinator in the project you want to set up.

```text
Act as my coordinator. Set up Verdict in this repository for the task below.
Keep control of the approved contract. Give implementation to a separate worker.

1. Run `oss-verdict --version` and `oss-verdict skill`. If the CLI is missing, install it with
   cargo install --locked --git https://github.com/gethamster/verdict oss-verdict-cli
   Then read the skill. Follow this repository’s instructions and keep existing settings.
2. Check the current revision and build. Read the existing contracts and CI commands.
   If .oss-verdict/contract.toml is missing, run `oss-verdict init` once.
   Verify that the selected test command runs real tests. Report any existing failures.
3. Turn my request into a short list of observable requirements. Reuse existing checks.
   For each gap, propose a claim, what would disprove it, and a check that can fail.
   Set `expect` when a specific test must run. Pin check scripts in `files`.
4. Keep one project contract unless the project uses separate change contracts.
   Increase the version if a frozen contract changes. Keep existing requirements.
5. Run `oss-verdict validate --all`. Show me what changes and what remains untested.
   Wait for my approval. Then run `oss-verdict freeze --all` before implementation.
   Record the contract version and digest. Keep the approved checks outside the worker’s control.
6. Give the worker the task. On completion run `oss-verdict run --all --brief`.
   0  Report the accepted files, requirements, and any failed optional checks.
   1  Return the failed requirement and evidence to the worker. Keep the contract fixed.
   2  Read `oss-verdict show --all`. Report any missing evidence.
   3  Read the error. Check whether a verdict already exists before you retry.
   4  Retry when the store is available.
7. Read `oss-verdict show --all`. For raw JSON use `oss-verdict show --contract FILE --json`
   for each contract. If new behavior appears, ask me whether to protect it in a new version.

Task: [describe the change and the result you expect]
```

## How it works

- A **contract** lists obligations, each with a claim, a falsifier, and a check (a shell command). Freezing locks the contract with a digest before coding starts.
- A **verdict** covers one set of files in one environment. A contradicted mandatory obligation gives REJECT. If any other mandatory result is missing or inconclusive, the decision is UNDECIDED. When all mandatory obligations have support, the decision is ACCEPT.
- **Records** are insert-only: contracts, attempts, artifacts, evidence, and verdicts.

The full rules are in [docs/how-it-works.md](docs/how-it-works.md).

## Documentation

| Page | Covers |
|---|---|
| [CLI reference](docs/cli.md) | Commands, the contract file, change contracts, checks, inputs and reuse, the artifact, redoing a verdict, stores, output and exit codes |
| [Coding agents](docs/coding-agents.md) | The loop, the next task, the skill, the Claude Code Stop hook |
| [How it works](docs/how-it-works.md) | Obligations, evidence and the verdict rules |
| [Running the service](docs/server.md) | `oss-verdict-server` and its HTTP API |
| [CI and merge gates](docs/ci-and-gates.md) | Running it in CI, GitHub Actions, and gating a merge on any git server |
| [Verdict predicate](docs/verdict-predicate-v1.md) | The in-toto output, field by field |
| [Attributes](docs/attributes.md) | The OpenTelemetry attributes that the service reads from traces |

## Contributing

Issues and pull requests are welcome. See the [contribution guide](CONTRIBUTING.md). [AGENTS.md](AGENTS.md) describes the layout and conventions. Before opening a pull request, run:

- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`
- `scripts/verify-contract.sh`

Changes to files under `contract/` need maintainer approval.

## License

MIT. See [LICENSE](LICENSE).
