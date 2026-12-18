# Verdict

**Did the agent do what you asked?** Verdict checks the exact files against requirements you agreed on before work started.

You or your agent write a contract. Each requirement has a check and a description of what would prove it false. Freeze the contract. When the agent finishes, run the checks. Verdict shows which requirement failed and the evidence for that decision.

| Requirement | Actual result | Verdict |
|---|---|---|
| Print `hello, world` | `hello, world` | **ACCEPT** |
| Print `hello, world` | `hello world` | **REJECT** |

One missing comma changes the verdict. A missing check result can leave the decision open. A pass only covers the requirements you specified.

[Install](#install) · [Use with an agent](#use-with-an-agent) · [Compare behavior](#compare-behavior) · [CLI](docs/cli.md) · [Contribute](CONTRIBUTING.md)

## Install

Verdict runs locally with SQLite. You need Rust 1.85 or later and a POSIX shell. For Windows, install [Git for Windows](https://gitforwindows.org) for `sh`. Use Git for projects under Git version control.

From the root of this checkout, install the CLI and run the example.

```sh
cargo install --locked --path crates/oss-verdict-cli
oss-verdict demo
```

The demo runs the two cases above in a temporary folder. It deletes the folder when it finishes. The demo succeeds when the first case passes and the second fails.

Once the public repository is available, you can install the same CLI directly.

```sh
cargo install --locked --git https://github.com/gethamster/verdict oss-verdict-cli
```

## Use with an agent

Give your coding agent this instruction in a project that has tests.

```text
Read the instructions from oss-verdict skill.
Use the existing contract. If there is no contract, run oss-verdict init.
Propose one check for each requirement in my request.
Tell me which requirements you cannot check. Show me the contract.
Wait for my approval. Then freeze the contract before you change the code.
Run oss-verdict run --brief after the change.
Report the decision and the evidence for each failed or unknown requirement.
Do not weaken a check to get a pass.
```

For a shared project, let a reviewer control the frozen contract and the [merge gate](docs/ci-and-gates.md). A local freeze alone cannot verify who approved a requirement.

## Quick start

Use a project that builds and has a lock file if its package manager needs one. Review each shell command before you run it. A check can execute code from the project.

<!-- quickstart -->
```sh
oss-verdict init
# Review .oss-verdict/contract.toml. Set the test command if necessary.
oss-verdict validate
oss-verdict freeze
# Make the change.
oss-verdict run --brief
oss-verdict show
```
<!-- /quickstart -->

`init` creates a starter contract. `validate` checks its structure. Only `run` executes the checks in this sequence. `show` reads the stored verdict for the current files. If a file changes, run the checks again.

### Check a specific requirement

A test runner can exit successfully when it finds no matching tests. Use `expect` to require evidence that the selected test ran. Add this example to a Rust project that has the named test.

```toml
[[check]]
id = "rate-limit"
run = "cargo test rate_limit"
expect = "test api::tests::rate_limit_returns_429 ... ok"

[[obligation]]
id = "rate-limited"
claim = "The server returns HTTP 429 for the first request above the limit."
falsifier = "The first request above the limit gets a different status code."
check = "rate-limit"
```

If you change a frozen contract, increase its `version` and freeze the new version. Use [`extends`](docs/cli.md#comparing-two-versions-of-a-contract) to see which protections changed.

### Read the result

| Exit code for `run` | Meaning | Next step |
|---|---|---|
| 0 | Accept | Use the evidence for these files. |
| 1 | Reject | Read the failed check. Correct the work. |
| 2 | No decision | Check the missing evidence or the result of a concurrent run. |
| 3 | Error | Read the diagnostic before you retry. |
| 4 | Store unavailable | Retry when the store is available. |

Use `oss-verdict status` for a short report. Use `oss-verdict show --json` for the stored verdict. Use `oss-verdict show --format in-toto` for an unsigned [in-toto statement](docs/verdict-predicate-v1.md).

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

## Follow accepted work

Use `oss-verdict run --fixes 12` to declare that a change repairs accepted verdict 12. To verify the repair, reproduce the failure on the earlier files and the pass on the new files. Use the same input and expectation.

```sh
oss-verdict rate
oss-verdict rate --last 1
oss-verdict rate --window-days 30
```

The first command shows the share of accepted file sets without a reported correction. The second shows the latest file set. The third selects work at least 30 days old.

A person can record a clean check. If they check the files on day two, the report still shows day two a week later. Without follow-up, the result stays unknown. [Read the counting rules](docs/cli.md#read-the-boomerang-rate).

## Learn more

| Task | Guide |
|---|---|
| Set up a coding agent or a Claude Code Stop hook | [Coding agents](docs/coding-agents.md) |
| Write contracts, reuse checks or record repairs | [CLI reference](docs/cli.md) |
| Understand how evidence determines a verdict | [Verdict rules](docs/how-it-works.md) |
| Check pull requests | [Continuous integration](docs/ci-and-gates.md) |
| Run the optional server with SQLite or PostgreSQL | [Server and API](docs/server.md) |
| Connect OpenTelemetry traces through ClickHouse | [Trace attributes](docs/attributes.md) |

## Contribute

Start with [the contribution guide](CONTRIBUTING.md). It explains how to report a problem, propose a change and run the checks.

## License

[MIT](LICENSE). Third-party materials retain their own licenses and notices.
