# Contribute to Verdict

You can start with an issue or submit a pull request directly. Use the same contract for the failing example, the fix and the review.

## Agree on the result

**The contract author and the implementer must be different people or agents.** If you use agents, ask the coordinator to write the contract and assign a different agent to implement the change. If you work alone, open an issue and ask a maintainer to supply the contract. You can also write the contract and hand the implementation to a different person or agent.

1. The contract author states what must happen and what result would disprove it. They write the check and list its test files in `files`. Verdict freezes their exact bytes. A rename or a change to line endings needs review.
2. A maintainer reviews the exact version. The author freezes it before the implementer starts. The reviewer keeps the frozen record outside the checkout.
3. The implementer fixes the code. If a requirement is wrong, the author revises the contract and increases its version. Get approval and freeze the revision before you continue.

An `author` field is a declaration. It does not prove who wrote the contract. Link the review and identify the two roles in the pull request. Reviewers must check the handoff. The automated check only verifies that the instructions are present.

## Choose the contract

| File | What it protects |
| --- | --- |
| [`.verdict/contract.toml`](.verdict/contract.toml) | The checks every contribution must pass. Change this only for a lasting project rule. |
| [`.verdict/changes/`](.verdict/changes/) | One folder per behavior change. Use a distinct thread. Keep its tests with the contract or list the paths to them. |
| [`contract/`](contract/) | Frozen reference tests. Leave these files and their manifest unchanged. Report a problem to a maintainer. |

Use an existing change contract if it already covers the work. You do not need a new file for each commit. A change contract stays separate from the standing contract. A project run includes both. Never remove another contribution's checks to make a run pass.

## Run a change end to end

Fork the repository and clone your fork. Start at the repository root on an up-to-date copy of main. Install Git, Python 3.11 or later and the [pinned Rust toolchain](rust-toolchain.toml). Build the CLI from trusted main before you switch to the proposed change. Keep it outside the checkout.

```sh
review_bin=$(mktemp -d)
cargo install --locked --path crates/verdict --root "$review_bin"
export PATH="$review_bin/bin:$PATH"
```

Create a branch for your change. Read the [project guide](AGENTS.md). For a CLI change, update the [CLI guide](docs/cli.md) and [agent instructions](skills/verdict/SKILL.md).

The example below uses the [project safety contract](.verdict/changes/project-safety/contract.toml) already in this repository. For new work, substitute the path the contract author supplied.

The contract author validates and freezes the selected contract. The reviewer runs its checks before implementation in a clean test environment. For this example, the checked-in fix should pass. For a bug, keep the failing test name, the actual result and the exit code.

```sh
contract=.verdict/changes/project-safety/contract.toml
verdict validate --contract "$contract"
verdict freeze --contract "$contract"
verdict run --contract "$contract"
```

Give the implementer the contract path and the failure. Use the same store and environment to verify the fix. The reviewer runs the original checks again on the candidate. A local freeze is useful for reproduction. It does not grant approval.

```sh
verdict run --contract "$contract" --no-reuse
verdict show --contract "$contract" --json
```

The expected decision on the fixed files is `accept` with exit code 0. A repeat run with `--no-reuse` needs `verdict:redo` on a shared service. A targeted pass says nothing about other contracts. Save output **outside the repository**. Files you add inside it can change the result.

## Check the whole project

Use Docker and the version of Dagger in [dagger.json](dagger.json). The repository also uses shell scripts, Python 3 and Git. First inspect the proposed commands. Checks run code. Use an isolated checkout with no secrets or write access to the upstream repository for untrusted changes.

```sh
scripts/verify-contract.sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
dagger call check
```

The [full checks](docs/ci-and-gates.md#this-repositorys-own-checks) include PostgreSQL, the OpenTelemetry Collector, ClickHouse, a Windows compilation check and a freeze of the repository contracts in a temporary database. That freeze checks the contract files and their declared inputs. It does not execute their commands. Windows runtime tests need a Windows host.

For a full local rehearsal, the contract author freezes the reviewed contracts before implementation. The reviewer then runs the complete set on the proposed merge. Replace `origin/main` with the upstream target if your fork uses another remote.

```sh
# Contract author
verdict validate
verdict freeze --all

# Reviewer
git fetch origin main
verdict run --all --base origin/main --env ci-gate
```

For a shared [merge gate](docs/ci-and-gates.md#a-gate-over-every-contract), an authorized author or reviewer freezes the approved versions. Keep that permission off the implementer’s account. The gate runs the last command on the exact candidate against the current target. If main moves, check the new candidate. Do not freeze an unreviewed version in the gate.

## Submit for review

Open a [pull request](https://github.com/gethamster/verdict/pulls). Include the contract path and version, who wrote it, who implemented it, what failed before and what passed after. List checks you could not run. If a check fails, fix the code and push to the same pull request. If the contract must change, return it to its author for a new version.

## Report a problem

Search [GitHub Issues](https://github.com/gethamster/verdict/issues) before filing a report. Include the output of `verdict --version`, your operating system and store type, a small reproduction, the command, the expected and actual results, and the exit code. For a feature request, show the task and the output you need.

Remove credentials, private paths and sensitive data. Report possible security problems privately to a maintainer.
