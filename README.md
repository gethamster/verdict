# oss-verdict

[![License: Apache-2.0 with Commons Clause](https://img.shields.io/badge/license-Apache--2.0%20%2B%20Commons%20Clause-blue)](LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange?logo=rust)](rust-toolchain.toml)

Freeze what "done" means before an agent starts, run the checks that prove it after, and get a verdict for the exact files.

Agents say "done" when the tests never ran, when "done" was never pinned down, or when the code changed after the last run. oss-verdict fixes the checks for a task before the work starts, makes every obligation say what would prove it false, and records a verdict tied to a digest of the files, with exit codes an agent, a hook or CI can act on.

> Early stage: the CLI, the verdict rules and the HTTP API work, and may still change.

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

## Highlights

- **"Done" is defined first.** The obligations and the checks that prove them are frozen before the work. A frozen version never changes, and every verdict names the version it was judged against.
- **Bound to the exact files.** A verdict names a digest of the bytes of the files it judged, so changed files need a new verdict.
- **No averaging.** One contradicted mandatory obligation rejects, whatever else passed. The rules are fixed and versioned.
- **Cheap to keep current.** A check can declare the files it depends on. After an unrelated change its pass is reused, and the new verdict says so.
- **Local by default.** One binary and one SQLite file, with nothing to start. Use Postgres or a shared server when a team needs one.
- **Made for agents.** An agent skill, a Claude Code Stop hook, and exit codes that agents and CI can act on.
- **Standard formats.** Markdown for people, JSON for tools, and in-toto statements ready to sign.
- **Tracks what comes back.** Label accepted work that later needed fixing, or, with the service reading traces, let a trace correction label it. Read the Boomerang Rate.
- **Reads your OpenTelemetry traces.** Run the service on Postgres to follow any OTel Collector that feeds ClickHouse. Per thread it shows model calls and tokens (GenAI conventions), plus cost, checks and corrections from a few optional attributes of its own.

## Install

With Rust 1.85 or newer, install the command, and the server if you run the service:

```sh
cargo install --locked --git https://github.com/gethamster/oss-verdict oss-verdict-cli
cargo install --locked --git https://github.com/gethamster/oss-verdict oss-verdict-server
```

While the repository is private, cargo needs your git credentials for it: set `CARGO_NET_GIT_FETCH_WITH_CLI=true` so that it fetches with the `git` command.

It needs a POSIX shell, and git for projects under git. It works on macOS, Linux, WSL and Windows, where it needs [Git for Windows](https://gitforwindows.org) for `sh`.

## Quick start

In a project that is committed and builds, so lock files exist (a check that creates or changes a judged file stops the run):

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

To change a frozen contract, bump its `version` and freeze again ([the contract file](docs/cli.md#the-contract-file)). `run` exits 0 on accept, 1 on reject, 2 when undecided, 3 on an error and 4 when the store is unavailable ([what to do for each](docs/cli.md#output-and-exit-codes)).

A repository can also keep a contract for each change, in `.oss-verdict/changes/<name>/contract.toml`. `oss-verdict freeze --all` freezes them with the standing contract, and `oss-verdict run --all` judges the files against every one ([change contracts](docs/cli.md#change-contracts)).

A verdict is for every file, so any change needs a new one. To keep that cheap, a check can declare its `inputs`, the files or folders its result depends on:

```toml
[[check]]
id = "rate-limit"
run = "cargo test rate_limit"
inputs = ["src/api", "Cargo.lock"]
```

When judging new work, `run` can reuse a check's last pass if its inputs are unchanged. `oss-verdict show --checks` previews which checks would run. `run --no-reuse` disables reuse of individual checks. An existing verdict for these exact files still stands. List everything the check reads in its [inputs](docs/cli.md#inputs-and-reuse).

[`oss-verdict status`](docs/cli.md#status) groups obligations by result. Use `--format full` to see the source and cited evidence for each one.

Three more things a contract or a run can say:

- `parallel = true` at the top of a contract lets its checks run at the same time ([checks](docs/cli.md#checks)).
- `oss-verdict run --redo REASON` judges the same files again when the machine, not the files, caused a reject. The earlier verdict stays on record ([redoing a verdict](docs/cli.md#redoing-a-verdict)).
- `oss-verdict run --brief` shows only the last lines of the checks that failed, which is what an agent needs to read. Those lines are kept with the verdict's evidence, and `oss-verdict show` prints them again ([checks](docs/cli.md#checks)).

## Compare behavior

A program can give the same answer twice and be wrong the second time. Suppose a catalog changes the required revision from `a` to `b`. The display still shows `a`. Compare the displayed value and the result of checking it against the selected catalog.

Try this example in an empty directory with Python 3 and a POSIX shell. The two files represent the display and catalog values.

```sh
printf '%s\n' 'a a' > before
printf '%s\n' 'a b' > after
cat > observe <<'PY'
#!/usr/bin/env python3
import json, sys
from pathlib import Path

shown, expected = Path(sys.argv[1]).read_text().split()
print(json.dumps([{"input": "linux", "output": {
    "shown": shown, "expected": expected, "matches_catalog": shown == expected
}}]))
PY
chmod +x observe
oss-verdict compare before after --probe ./observe
```

The report shows the fields that changed.

```text
Before  {"expected":"a","matches_catalog":true}
After   {"expected":"b","matches_catalog":false}
```

`compare` reports differences. The contract decides whether the result is acceptable. A release can also require an independently approved revision. See [saved observations and live probes](docs/cli.md#compare-behavior).

## Check a repair

Use [`run --fixes 12`](docs/cli.md#record-a-repair) to declare a repair of accepted verdict 12. To demonstrate the fix, show the same check failing on the earlier files and passing on the new ones. Rechecking files can change the current verdict. The history still counts earlier reports.

## See what came back

```sh
oss-verdict rate                    # Show reported corrections since acceptance
oss-verdict rate --last 1           # Inspect the latest accepted file set
oss-verdict rate --window-days 30   # Compare work at least 30 days old
```

You can check the [Boomerang Rate](docs/cli.md#read-the-boomerang-rate) as soon as Verdict accepts work. The report separates time since acceptance from the last clean check. If a person checked the files on day two and you read the report on day nine, the check still says day two. Without a follow-up report, the outcome stays unknown.

## With Claude Code and other agents

1. Once per project, run `oss-verdict init` and install the skill, which teaches the agent the loop:

   ```sh
   mkdir -p .claude/skills/oss-verdict && oss-verdict skill > .claude/skills/oss-verdict/SKILL.md
   ```

2. Ask the agent to write obligations for the task. Review them, then run `oss-verdict freeze`.
3. The agent does the work and runs `oss-verdict run` before it says it is done.
4. On a reject it fixes the work, never the contract. When a review or a bug report finds something the obligations missed, it adds the obligation that would have caught it.

Add the [Stop hook](docs/coding-agents.md#a-stop-hook) and Claude is sent back once, with the verdict, when it tries to finish on a reject. Other agents read the same skill: [docs/coding-agents.md](docs/coding-agents.md).

## How it works

- A **contract** lists obligations, each with a claim, a falsifier and a check (a shell command). It is frozen with a digest.
- A **verdict** judges one set of files in one environment. Every obligation gets a state from fresh evidence, and the mandatory ones decide: any contradicted rejects, any unknown or inconclusive asks for more evidence, and all supported accepts.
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
| [Attributes](docs/attributes.md) | The OpenTelemetry attributes oss-verdict reads from traces |

## Contributing

Issues and pull requests are welcome. [AGENTS.md](AGENTS.md) describes the layout and conventions. Before opening a pull request, run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `scripts/verify-contract.sh`. Files under `contract/` change only with maintainer approval.

## License

Apache License 2.0 with the Commons Clause. See [LICENSE](LICENSE).
