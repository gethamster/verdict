# Verdict

[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange?logo=rust)](rust-toolchain.toml)

Use Verdict to find out if the work an agent did is the work you asked for.

Before the work starts, you write a contract that says what "done" means. Each obligation in it has a claim, a falsifier (what would prove the claim false) and a check (a shell command). An obligation can also name the decision it enforces, so the contract holds what you decided and not only what your tests cover. After the work, you or your agent run the checks through Verdict and get a verdict for the exact files. Verdict shows ACCEPT, REJECT with the obligation that failed, or a request for more evidence. You read which obligation failed instead of reading every pull request to find it.

| Step | Command | Result |
|---|---|---|
| 1. Say what "done" means | `oss-verdict init` | A contract in `.oss-verdict/contract.toml` with a check that runs your tests. You add one obligation for each thing the task must make true. |
| 2. Freeze it | `oss-verdict freeze` | The contract is fixed before the work starts. To change it, you bump `version` and freeze again. |
| 3. Do the work | | You or your agent change the code. |
| 4. Get a verdict | `oss-verdict run` | The checks run on the exact files. You get ACCEPT (exit 0), REJECT (exit 1) or an undecided result (exit 2), with the state and evidence of each obligation. |

To see the full loop on a sample project, run `oss-verdict demo`.

## Highlights

- **"Done" is defined first.** You freeze the obligations and their checks before the work starts. A frozen version does not change, and each verdict names the version it used.
- **Bound to the exact files.** Each verdict names a digest of the files it covers. If a file changes, you need a new verdict.
- **No averaging.** If one mandatory obligation is contradicted, the verdict is REJECT, even when all other checks pass. The rules are fixed and versioned.
- **Cheap to keep current.** A check can declare the files it depends on. After an unrelated change, the run reuses the last pass of that check, and the new verdict says so.
- **Local by default.** It is one binary and one SQLite file, and you do not start a service. A team can use Postgres or a shared server.
- **Made for agents.** It has an agent skill, a Claude Code Stop hook, and exit codes that agents and CI can act on.
- **Standard formats.** Markdown for people, JSON for tools, and in-toto statements that you can sign.
- **Compares behavior.** [`oss-verdict compare`](docs/cli.md#compare-behavior) shows how the results changed for the same inputs. You decide which changes belong in the contract.
- **Tracks what comes back.** Use [`oss-verdict run --fixes 12`](docs/cli.md#record-a-repair) to declare a repair of verdict 12. A correction in a trace can also identify work that needed a fix. [`oss-verdict rate`](docs/cli.md#read-the-boomerang-rate) shows the share of accepted work without a correction report. It shows clean checks and unknown results separately.
- **Reads your OpenTelemetry traces.** Run the service on Postgres to follow any OTel Collector that writes to ClickHouse. For each thread, it shows model calls and tokens (GenAI conventions). With a few optional attributes, it also shows cost, checks and corrections.

## Install

You need Rust 1.85 or newer. From a checkout of this repository, install the command with `cargo install --locked --path crates/oss-verdict-cli`.

Once the public repository is available, you can install the command directly.

```sh
cargo install --locked --git https://github.com/gethamster/verdict oss-verdict-cli
```

If you run the service, also install the server.

```sh
cargo install --locked --git https://github.com/gethamster/verdict oss-verdict-server
```

You need a POSIX shell, and git for projects that use git. It works on macOS, Linux, WSL and Windows. On Windows, it needs [Git for Windows](https://gitforwindows.org) for `sh`.

## Quick start

Start in a project that is committed and that builds, so its lock files exist. If a check creates or changes a judged file, the run stops.

<!-- quickstart -->
```sh
oss-verdict init      # a contract whose check runs your tests
# edit .oss-verdict/contract.toml: one obligation per thing the task must make true
oss-verdict freeze    # before the work: from here on the contract is fixed
# ... the work happens ...
oss-verdict run       # after it: run the checks and print the verdict
oss-verdict show      # the verdict again, any time
```
<!-- /quickstart -->

An obligation names what the work must make true, what would prove it false, and the check that looks:

```toml
[[check]]
id = "rate-limit"
run = "cargo test rate_limit"
expect = "test api::tests::rate_limit_returns_429 ... ok"

[[obligation]]
id = "rate-limited"
claim = "A client over its limit gets 429, not 500."
falsifier = "the 101st request in a minute gets anything but 429"
check = "rate-limit"
```

To change a frozen contract, bump its `version` and freeze again ([the contract file](docs/cli.md#the-contract-file)). `run` exits with one of these codes ([what to do for each](docs/cli.md#output-and-exit-codes)):

- 0: accept.
- 1: reject.
- 2: undecided.
- 3: error.
- 4: the store is unavailable.

A repository can also keep a contract for each change, in `.oss-verdict/changes/<name>/contract.toml`. `oss-verdict freeze --all` freezes them with the standing contract. `oss-verdict run --all` judges the files against each of them ([change contracts](docs/cli.md#change-contracts)).

A verdict covers the [files it judged](docs/cli.md#the-artifact). Changes to those files need a new verdict. To keep this cheap, a check can declare its `inputs`: the files or folders that its result depends on.

```toml
[[check]]
id = "rate-limit"
run = "cargo test rate_limit"
inputs = ["src/api", "Cargo.lock"]
```

While those files do not change, `run` reuses the last pass of the check and does not run it. The verdict names the checks that did not run. `oss-verdict show --checks` tells you what a run would do with each check now, and `run --no-reuse` repeats the checks for new files. Use `run --redo REASON` to repeat them for files that already have a verdict. Inputs are your promise, because nothing records what a check reads ([inputs and reuse](docs/cli.md#inputs-and-reuse)).

A contract or a run can also say these things:

- `parallel = true` at the top of a contract lets its checks run at the same time ([checks](docs/cli.md#checks)).
- `oss-verdict run --redo REASON` judges the same files again when the machine caused a reject, not the files. The earlier verdict stays on record ([redoing a verdict](docs/cli.md#redoing-a-verdict)).
- `oss-verdict run --brief` shows only the last lines of each check that failed, which is what an agent needs to read. Those lines are kept with the evidence of the verdict, and `oss-verdict show` prints them again ([checks](docs/cli.md#checks)).

## With Claude Code and other agents

1. Once per project, run `oss-verdict init` and install the skill. The skill teaches the agent the loop:

   ```sh
   mkdir -p .claude/skills/oss-verdict && oss-verdict skill > .claude/skills/oss-verdict/SKILL.md
   ```

2. Ask the agent to write obligations for the task. Review them, then run `oss-verdict freeze`.
3. The agent does the work. Before it says the work is done, it runs `oss-verdict run`.
4. On a reject, the agent fixes the work and does not change the contract. When a review or a bug report finds something that the obligations missed, the agent adds the obligation that would have caught it.

Add the [Stop hook](docs/coding-agents.md#a-stop-hook), and Claude Code sends Claude back once, with the verdict, when it tries to finish on a reject. Other agents read the same skill: [docs/coding-agents.md](docs/coding-agents.md).

## For agents

Copy this prompt into your agent (Claude Code, Codex or another harness) in the repository that you want to set up:

```text
Set up Verdict in this repository and use it for the task I give you.

1. Run `oss-verdict --version`. If the command is not found, install it (this needs Rust 1.85 or newer):
   cargo install --locked --git https://github.com/gethamster/verdict oss-verdict-cli
2. Make sure the repository is committed and builds, so its lock files exist.
3. Use .oss-verdict/contract.toml if it exists. Otherwise, run `oss-verdict init` and make sure the check runs the project tests.
4. Install the skill and read it:
   mkdir -p .claude/skills/oss-verdict && oss-verdict skill > .claude/skills/oss-verdict/SKILL.md
   If your harness reads skills from a different folder, put the file there.
5. Write the obligations for the task in .oss-verdict/contract.toml. Add one [[obligation]] for each thing the task must make true. Give each obligation an id, a claim, a falsifier (what would prove the claim false) and a check (the id of a [[check]] whose command tests exactly that claim). If a pass must print a specific line, set `expect` on the check.
6. Run `oss-verdict validate`. Fix the contract until the command says it is valid.
7. Show me the obligations. Wait for my approval before you freeze.
8. Run `oss-verdict freeze` before you change any code. Commit .oss-verdict/contract.toml and .oss-verdict/.gitignore.
9. Do the work.
10. Before you say the work is done, run `oss-verdict run --brief` and read the exit code:
    0 (accept): the work is done.
    1 (reject): read which obligation is contradicted and what the failed check printed. Fix the work. Do not change the contract. Then run again.
    2 (undecided): use `oss-verdict status` to identify missing evidence. If another run issued the verdict first, use `oss-verdict show` to read it.
    3 (error): read the diagnostic. If a repair link failed after acceptance, retry only the link with the original verdict numbers.
    4 (unavailable): the store could not be reached. Try again.
11. Run `oss-verdict show` to print the verdict again. Add `--format json` when a program reads it.
12. To change a frozen contract, bump `version` in the file and run `oss-verdict freeze` again. Do this only after I approve the change.
```

## How it works

- A **contract** lists obligations. Each obligation has a claim, a falsifier and a check (a shell command). You freeze the contract with a digest.
- A **verdict** covers one set of files in one environment. Each obligation gets a state from fresh evidence, and the mandatory obligations set the result. If any is contradicted, the result is reject. If any is unknown or inconclusive, more evidence is necessary. If all are supported, the result is accept.
- **Records** are insert-only: contracts, attempts, artifacts, evidence and verdicts.

The rules are in [docs/how-it-works.md](docs/how-it-works.md).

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

Issues and pull requests are welcome. See the [contribution guide](CONTRIBUTING.md). [AGENTS.md](AGENTS.md) describes the layout and the conventions. Before you open a pull request, run these commands:

- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`
- `scripts/verify-contract.sh`

Changes to files under `contract/` need maintainer approval.

## License

MIT. See [LICENSE](LICENSE).
