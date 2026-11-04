# oss-verdict

[![CI](https://github.com/gethamster/oss-verdict/actions/workflows/ci.yml/badge.svg)](https://github.com/gethamster/oss-verdict/actions/workflows/ci.yml)
[![License: Apache-2.0 with Commons Clause](https://img.shields.io/badge/license-Apache--2.0%20%2B%20Commons%20Clause-blue)](LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange?logo=rust)](rust-toolchain.toml)

Check that agent work stays done. Freeze what "done" means before the work, run the checks that prove it after, and get a verdict for the exact files.

> Early stage: the CLI, the verdict rules and the HTTP API work. Prebuilt binaries, native Windows, a pull request check and tracking of accepted work that later comes back are coming.

<!-- demo -->
```text
$ oss-verdict demo
Sample project in /tmp/oss-verdict-demo-VWN5mj (deleted afterwards), held in memory.

1. hello.sh prints "hello, world":

## oss-verdict: ACCEPT

| | |
|---|---|
| Contract | `local/demo/hello v1` |
| Artifact | `sha256:b4bc3ede7b82b0fb0d53f71ce3c1b9072e5d67ee4c2c5a40569f37aae8d9099e` (manifest) |
| Environment | `macos-aarch64` |
| Evaluator | `oss-verdict-evaluator-1` |
| Verdict | #1 |

| Obligation | Mandatory | State | Evidence |
|---|---|---|---|
| `greets`: hello.sh prints exactly "hello, world". | yes | supported | #1 `greeting` pass (exit 0, 13 ms) |

2. Now hello.sh prints "hello world", without the comma:

## oss-verdict: REJECT

| | |
|---|---|
| Contract | `local/demo/hello v1` |
| Artifact | `sha256:76f9c7ab7742b1dc8b6462451bfa51ce656d6f6867c7bf72868a9090c8b60411` (manifest) |
| Environment | `macos-aarch64` |
| Evaluator | `oss-verdict-evaluator-1` |
| Verdict | #2 |

| Obligation | Mandatory | State | Evidence |
|---|---|---|---|
| `greets`: hello.sh prints exactly "hello, world". | yes | contradicted | #2 `greeting` fail (exit 1, 10 ms) |

Next: repair or reject

Same contract, two artifacts, two verdicts. On your own project: `oss-verdict init`, `oss-verdict freeze` before the work, and `oss-verdict run` after it.
```
<!-- /demo -->

## Highlights

- **"Done" is defined first.** The obligations and the checks that prove them are frozen before the work, so they can't be bent to fit it afterwards.
- **Bound to the exact files.** A verdict names a digest of the files it judged (on a clean checkout, the git tree), so changed files need a new verdict.
- **Honest answers.** Each obligation is supported, contradicted, unknown or inconclusive. States are never averaged, and "not known yet" is a valid answer.
- **Local by default.** One binary and one SQLite file, with nothing to start. Use Postgres or a shared server when a team needs one.
- **Made for agents.** An agent skill, a Claude Code Stop hook, and exit codes that agents and CI can act on.
- **Standard output.** Markdown for people, JSON for tools, and in-toto statements ready to sign.

## Install

With Rust 1.85 or newer, from a clone:

```sh
git clone https://github.com/gethamster/oss-verdict
cargo install --path oss-verdict/crates/oss-verdict-cli
```

It needs git and a POSIX shell, and works on macOS, Linux and WSL.

## Quick start

In your project:

<!-- quickstart -->
```sh
oss-verdict init      # a contract whose check runs your tests
oss-verdict freeze    # before the work: from here on the contract is fixed
# ... the work happens ...
oss-verdict run       # after it: run the checks and print the verdict
oss-verdict show      # the verdict again, any time
```
<!-- /quickstart -->

`init` writes `.oss-verdict/contract.toml`. Add an obligation for each thing the work must make true, each with a check that would fail if it didn't ([the contract file](docs/cli.md#the-contract-file)). To change a frozen contract, bump its `version` and freeze again.

`run` exits 0 on accept, 1 on reject, 2 when undecided, 3 on an error and 4 when the store is unavailable ([what to do for each](docs/cli.md#output-and-exit-codes)).

## With Claude Code and other agents

1. Install the skill, which teaches the agent the loop:

   ```sh
   mkdir -p .claude/skills/oss-verdict && oss-verdict skill > .claude/skills/oss-verdict/SKILL.md
   ```

2. Ask the agent to write obligations for the task. Review them, then run `oss-verdict freeze`.
3. The agent does the work and runs `oss-verdict run` before it says it is done.
4. On a reject it fixes the work, never the contract. When a review or a bug report finds something the obligations missed, it adds the obligation that would have caught it.

Add the [Stop hook](docs/coding-agents.md#a-stop-hook) and Claude can't finish while the verdict is reject or undecided. Other agents read the same skill: [docs/coding-agents.md](docs/coding-agents.md).

## How it works

- A **contract** lists obligations, each with a claim, a falsifier and a check (a shell command). It is frozen with a digest.
- A **verdict** judges one set of files in one environment. Every obligation gets a state from fresh evidence, and the mandatory ones decide: any contradicted rejects, any unknown or inconclusive asks for more evidence, and all supported accepts.
- **Records** are insert-only: contracts, attempts, artifacts, evidence and verdicts.
- **Next:** watching accepted work for what comes back later, a revert, a reopened ticket or a fix, and reporting the share that held.

Trace and eval tools show what happened in a run or score an output. oss-verdict ties each verdict to one artifact and allows "unknown" as an answer. The rules are in [docs/how-it-works.md](docs/how-it-works.md).

## Documentation

| Page | Covers |
|---|---|
| [The command](docs/cli.md) | Commands, the contract file, checks, the artifact, stores, output and exit codes |
| [Coding agents](docs/coding-agents.md) | The skill, the Claude Code Stop hook, writing obligations with an agent |
| [How it works](docs/how-it-works.md) | Obligations, evidence, the verdict rules, traces |
| [Running the service](docs/server.md) | `oss-verdict-server` and its HTTP API |
| [Verdict predicate](docs/verdict-predicate-v1.md) | The in-toto output, field by field |
| [Attributes](docs/attributes.md) | The OpenTelemetry attributes it reads |

## Contributing

Issues and pull requests are welcome. [AGENTS.md](AGENTS.md) describes the layout and conventions. Run `cargo test` and `scripts/verify-contract.sh` before opening a pull request. Files under `contract/` change only with maintainer approval.

## License

Apache License 2.0 with the Commons Clause. See [LICENSE](LICENSE).
