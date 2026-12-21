# The `verdict` command

| Command | Does |
|---|---|
| `verdict demo` | Runs the whole loop on a sample project in a temporary directory. Needs only a POSIX shell. |
| `verdict init` | Writes `.verdict/contract.toml` with a check that runs the project's tests. |
| `verdict validate` | Checks the contract format. It warns if the generated example still needs a test command. It accepts `--contract` and `--all`. |
| `verdict freeze` | Freezes the contract, before the work. With `--contract FILE.md`, the contract is read from [a Markdown document](#a-contract-inside-a-markdown-document); with `--contract` more than once, each file is frozen as a contract of its own ([several contract files](#several-contract-files)). With `--all`, freezes the standing contract and every [change contract](#change-contracts). |
| `verdict run` | Runs the frozen checks on the current files and prints the verdict. With `--contract` more than once, judges the files against each file's contract, with one verdict each ([several contract files](#several-contract-files)). With `--all`, judges the files against the standing contract and every [change contract](#change-contracts), and with `--base REV` also requires every contract REV holds to still be judged. With `--redo REASON`, judges files that already have a verdict again ([redoing a verdict](#redoing-a-verdict)). A check that declares `inputs` is not run while they are unchanged since it passed; `--no-reuse` runs every check ([inputs and reuse](#inputs-and-reuse)). With `--tracked-list FILE`, a work tree that has no git index is judged as a checkout of its commit is ([trees without a git index](#trees-without-a-git-index)). With `--model NAME` and `--harness NAME`, records what did the work ([model and harness](#model-and-harness)), and with `--kind`, `--cost-usd` and `--duration-secs`, what the work was and took ([kind, cost and duration](#kind-cost-and-duration)). |
| `verdict show` | Prints the verdict for the current files again (with `--all`, [one line per contract](#change-contracts)), or with `--commit REV` for a commit's files, without touching your work tree: REV is checked out into a private temporary folder ([merge gates](ci-and-gates.md#a-merge-gate-on-any-git-server)). With `--commit`, the contract is read from the commit too, and `--contract` names a path inside it, relative to DIR. With `--issued-by CALLER`, only a verdict CALLER issued counts (below). With `--checks`, prints what `run` would do with each check now ([inputs and reuse](#inputs-and-reuse)). With `-q`, prints nothing and only exits with its code. With `--tracked-list FILE`, reads the files as a `run` with that list did ([trees without a git index](#trees-without-a-git-index)). |
| `verdict status` | [Groups one contract’s obligations by result](#status). Use `--format full` for sources and evidence or `--format json` for the status object. |
| `verdict derive DECISION` | [Propose requirements](#decision-tables) and compare them with the existing contract. |
| `verdict prove DECISION MODEL` | Check all the rules of a decision table or select one with `--rule ID`. |
| `verdict discover BEFORE AFTER` | [Generate inputs](#discover-changes) and compare two local programs. |
| `verdict compare BEFORE AFTER` | [Compare observed behavior](#compare-behavior) or run a trusted probe on each version. |
| `verdict extends OLD NEW` | Says whether the contract in NEW only adds to or tightens the one in OLD ([comparing two versions](#comparing-two-versions-of-a-contract)). Reads the two files only, and runs no check. |
| `verdict outcome VERDICT boomerang\|clean` | Records what happened to accepted work afterwards ([outcomes](how-it-works.md#outcomes-and-the-boomerang-rate)). VERDICT is the number in the Verdict row of `run` or `show` (`1` for `#1`). Use the same `--store` or `--server` as the run. |
| `verdict rate` | Shows the [Boomerang Rate](#read-the-boomerang-rate) since acceptance. `--last N` (1 to 1000) limits the sample. `--window-days D` (0 to 3650) sets a minimum age. With `--by model\|harness\|kind`, counts the attempts of the last `--since-days` days by that label instead ([counting attempts by label](#counting-attempts-by-label)). |
| `verdict traces THREAD` | Shows what the [traces](how-it-works.md#traces) say about a thread: from a service that reads them (`--server`), or from the Postgres database such a service writes to (`--store postgres://…`). Exits 2 when the thread has none, 3 when the store keeps no traces, and 4 when the service is not reading traces right now (retry). |
| `verdict completions <shell>` | Prints completions for bash, zsh, fish, PowerShell or elvish. |
| `verdict skill` | Prints the [agent skill](coding-agents.md#the-skill) that matches this binary. |

`-h` shows the common options; `--help` also shows the advanced ones.

## Output for programs

Use `--json` with `run`, `show`, `status`, `compare`, `discover`, `extends`, `rate` and `traces`. A report writes one JSON object to standard output. Progress and diagnostics go to standard error. If the command cannot produce a report, standard output can be empty. Check the exit code.

Use `--json` for one machine-readable object. With multiple contracts, read `decision` and the `contracts` array. Omit `--checks` and `--quiet` from `show --json`. The existing `--format json` option is still available for commands with `--format`. Use only one output option.

## The contract file

`.verdict/contract.toml` lists checks (shell commands) and the obligations they prove:

```toml
project = "my-project"
thread = "main"                  # the line of versions; leave it as init wrote it
version = 1                      # bump, then freeze again, to change anything below
parallel = true                  # the checks share no files, ports or other state

[[check]]
id = "tests"
run = "cargo test"
expect = "test result: ok"       # text a pass must print, matched as plain text
# timeout_secs = 600             # the default
# files = ["scripts/check.sh"]   # files the check depends on, frozen with the contract
# inputs = ["src", "Cargo.lock"]  # what its result depends on; while unchanged, its pass is reused

[[obligation]]
id = "tests-pass"
claim = "The test suite passes."
falsifier = "any test fails"
check = "tests"                  # the id of a [[check]]; obligations may share one
# mandatory = true               # the default; optional obligations never block a verdict
```

- **At the top:** `author` (who wrote the obligations, default `unspecified`) and `decision_refs` are optional.
- `parallel = true` at the top is your promise that the checks share no files, ports or other state, so `run` may run them at once ([how many](#checks)). Without it, or with `parallel = false`, `run` runs the checks one at a time on every machine. It is frozen with the contract, so adding or removing it needs a new `version`, and anything but `true` or `false` is refused. `init` writes it: remove the line if your checks share state.
- **On a check**, `files` lists the files the check depends on, such as a script it runs, by their path from the project directory, written with `/`. They are frozen with the contract: `freeze` stores each file's SHA-256 beside its path in the frozen check, so the hashes are part of the contract's digest ([what `run` does with them](#freezing)). A contract whose checks list no `files` freezes to the same digest as before `files` existed.
- **On a check**, `inputs` lists what the check's result depends on: files, or folders with everything under them, by their path from the project directory, written with `/`. While the files they name are unchanged, `run` reuses the check's recorded pass instead of running it ([inputs and reuse](#inputs-and-reuse)). They are frozen with the contract as listed, so they are part of its digest. A contract whose checks declare no `inputs` freezes to the same digest as before `inputs` existed.
- **On an obligation**, all optional:
  - `decision_ref`: the decision it enforces; [verdicts can be looked up by it](how-it-works.md#verdicts-by-decision). It is an opaque label that verdict never reads into, so a decision record's id such as a UUID, an ADR path or a URL all work.
  - `kind` and `origin`: a known name or your own, such as `security` or `review_finding` ([the rules](how-it-works.md#contracts-and-obligations)).
  - `acceptance_rule`, `applicability`, `scope` and `required_coverage` ([field reference](verdict-predicate-v1.md#contract)).
  - `limitations`: what the obligation's evidence does not show, as one string or as a list of strings. A list is frozen as its strings joined with `; `, so it is the same contract, with the same digest, as that one string. A list that is empty, or that holds an empty string or anything but strings, is refused (exit 3).
- At least one obligation must be mandatory. Unknown fields are refused.
- Defaults never change, so the same file always freezes to the same contract.
- `init` picks the project's test command (`cargo test`, `go test ./...`, `pytest` or `npm test`). `cargo test` and `go test` pass when a project has no tests, so for Rust and Go it adds a second check, listing the tests without running them, that requires at least one test. For an unknown project or a blank Node.js test script it writes a check that fails until you set it. Check that the command runs real tests. A successful exit alone cannot prove that a test ran.

### A contract inside a Markdown document

`--contract FILE` on `freeze`, `run` and `show` may name a Markdown document, such as a scope document, instead of a TOML file: a FILE whose name ends in `.md`. The contract is then what the document's one `toml verdict-contract` block holds:

````markdown
# Redact the logs

What is built, and why.

```toml verdict-contract
project = "my-project"
thread = "redact-logs"
version = 1

[[check]]
id = "tests"
run = "cargo test"

[[obligation]]
id = "tests-pass"
claim = "The test suite passes."
falsifier = "any test fails"
check = "tests"
```
````

- The block opens with a line that is exactly three backticks and `toml verdict-contract`, at the start of the line, and ends at the next line of three backticks. Its text is read as a contract file is: the same text in a `.toml` file freezes to the same digest, and every rule above applies. A TOML error names the line in the document.
- The document must hold exactly one such block. With none, more than one, or one that is never closed, the command exits 3 and says which, after the document's name. Other fenced blocks, such as a plain `toml` or `sh` one, are skipped whole.
- `freeze` (once the contract is frozen) and `run` (before the checks start) print one line on stderr with the SHA-256 of the whole document, as `verdict: contract source: FILE sha256:` and 64 hex digits, also with `-q` and `--brief`. FILE is the path as you gave it. So a document that was approved by its hash can be told from an edited one, and the text around the block cannot change unseen. `show` does not print the line. The hash is printed only: it is not part of the contract's digest and is not stored with the contract or the verdict.
- The document is found as a TOML file is: it may be anywhere, inside or outside the project, and with `show --commit` it is a path inside the commit. `--all` reads only `contract.toml` files, so a document is used only when `--contract` names it.
- A TOML contract file prints no such line: nothing changes for one.

### Several contract files

`--contract FILE` may be given more than once on `freeze`, `run` and `show`, so one command handles several contracts that live outside `.verdict/`: a scope document and the decision documents that apply to it, say.

```sh
verdict freeze --contract scope.md --contract decision-a.md
verdict run    --contract scope.md --contract decision-a.md
```

- Each FILE is a contract of its own, a Markdown document or a TOML file, with its own digest, checks, evidence and verdict, exactly as if it were the only one. They are taken in the order given.
- Every FILE is read before anything is frozen or judged. One that cannot be read, or a document without exactly one closed contract block, is exit 3 for the whole command, and nothing is frozen or judged.
- The same file given twice is exit 3, as are two files whose contracts are for the same project and thread; the line on stderr names both files. Give each contract a `thread` of its own.
- `freeze` prints one line per contract on stdout, as `freeze --all` does, and stops at the first that cannot be frozen.
- `run` and `show` give one result per selected contract and the [overall decision](#change-contracts). Options that require a single contract cannot be combined with several files.
- Each Markdown document gets its own `verdict: contract source: FILE sha256:` line on stderr, in the order given: from `run` all of them before the first check starts, from `freeze` each once its contract is frozen.
- With `show --commit REV`, every FILE is a path inside the commit.
- One `--contract` behaves as it always has: the plain verdict on stdout, not a line per contract. `--all` with `--contract`, once or more, is an error (exit 3).

## Freezing

`freeze` stores the contract and its digest. From then on it never changes: to change any check or obligation, bump `version` and freeze again. `run` never freezes, except with `--store memory` where nothing is kept, so the checks that judge the work are the ones frozen before it. A contract file edited without a version bump is refused.

The files a check lists in `files` are frozen too, so a script a check calls cannot be edited unnoticed:

- `freeze` reads each listed file and stores its SHA-256 with the contract. It exits 3, with nothing frozen, when a listed file does not exist, is not a regular file, is given as an absolute path, or leaves the project directory, through `..` or through a symbolic link.
- Before any check runs, `run` compares each listed file with its frozen hash. If one differs or is missing, `run` exits 3, names the file, runs no check and records nothing. Restore the file, or, to judge with it as it is now, bump `version` and freeze again.
- Freezing an unchanged contract again is fine, as before. Freezing one whose listed file has changed is refused like any other change: it needs a new `version`.
- Listed files are judged like every other file: they are part of [the artifact](#the-artifact) as before.

## Change contracts

`.verdict/contract.toml` is the standing contract. By default `verdict validate`, `freeze`, `run`, `show` and `status` include it and all change contracts. Use `--contract FILE` for an explicit selection. Each change has its own folder.

```text
.verdict/
  contract.toml              # the standing contract
  changes/
    redact-logs/
      contract.toml          # the contract for one change
      check.sh               # its scripts, beside it
```

- A change contract is an ordinary contract file. Give it a `thread` of its own, such as the change's name, so its versions and verdicts are its own. Two contracts for the same project and thread are refused.
- Keep a change's scripts beside its contract. Its checks run in the project directory like any others, so name a script by its path from there, and list it in `files` so it is frozen with the contract: `run = "./.verdict/changes/redact-logs/check.sh"` with `files = [".verdict/changes/redact-logs/check.sh"]`.
- `freeze --all` freezes the standing contract and then every `.verdict/changes/<name>/contract.toml`, in the order of the names, and prints a line for each. One that is already frozen and unchanged is fine, as with `freeze`. It stops at the first that cannot be frozen.
- `run --all` judges the files against the standing contract first and then every `.verdict/changes/<name>/contract.toml`, in the order of the names. Each is judged as its own contract, with its own checks, evidence and verdict, by the rules of a plain `run`.
  - Every contract must be frozen first. If one is not, was edited without a version bump, or lists a file that changed, `run --all` exits 3 before any check of any contract runs, and nothing is recorded.
  - The files are read and digested once, for all the contracts.
  - With multiple contracts, the text summary gives one overall decision and a row per contract. The project accepts only if every contract accepts. Use `--json` for one JSON object with `decision` and `contracts`. Each contract has its own decision and report or reason. With a single contract, the command returns the original record.
  - The text report sends failure details and progress to standard error. `--quiet` suppresses the text report. The JSON output contains no progress messages.
  - It exits 0 only when every contract accepts, and 1 when any rejects. Otherwise it exits with the worst of the others, in this order: 3 (a contract could not be judged), then 4 (unavailable), then 2 (undecided).
  - With `--fail-fast` (or `$OSS_VERDICT_FAIL_FAST`), it also stops at the first contract that does not accept: the later contracts' checks never run, they get no verdict, and their lines say `not judged`. Within a contract, fail-fast works as in a plain `run` ([above](#checks)).
  - `--redo` redoes one contract's verdict, so it cannot be combined with `--all`.

  ```text
  REJECT    1 of 2 contracts passed.
  local/my-project/main v3           accept
  local/my-project/redact-logs v1    reject
  ```

- `run --all --base REV` also makes sure every contract of the git revision REV, such as the branch the work started from, is still judged, so the work cannot drop or weaken a contract it would fail. For every contract file REV holds (the standing one and each change's), the project must hold that file byte for byte, or with a higher `version` of the same project and thread, which must be frozen like any contract. A contract that is missing, or changed without a higher version, stops the run with exit 3 before any check runs, naming its path (for example `.verdict/changes/redact-logs/contract.toml`). Contracts that are new since REV are judged as usual. REV's files are read from git's objects, so the work tree is not touched; a REV that git cannot resolve is exit 3. `--base` needs `--all`.
- `show --all` shows the same project summary for the verdicts the files already have, with `no verdict` for a contract that has none, puts the verdicts themselves on stderr, and exits by the same rule (a contract with no verdict counts as 2). With `--commit REV`, the contracts are the ones in that commit.
- `--all` makes the default project selection explicit. With `--contract FILE` only the selected file applies. For a single-contract option such as `--fixes`, `--redo` or `show --checks`, select a file if the project has multiple contracts.
- Every folder in `.verdict/changes/` must hold a `contract.toml`: one without is refused, so a contract cannot be set aside by renaming it. Files directly in `.verdict/changes/` are ignored.

### Missing contracts

Project `freeze`, `run`, `show` and `status` check for missing contracts. A missing path stops the command with exit code 3. Restore the file before you continue.

- Git supplies the names in `HEAD`. When possible, Verdict also checks the common ancestor with the local copy of the default branch or main or master. It does not fetch. A shallow clone or detached checkout can lack that history.
- A successful full SQLite freeze also saves change paths beside the database in `<database>.projects/`. The list belongs to the checkout, tenant and branch, or the detached commit. Keep this directory with the database. A new checkout or store can lack this history.
- To rename an unmerged change after a full local freeze, first ask the author to review the new path and all listed files. Use a new local SQLite store outside the checkout for the approved set. Keep the previous database and its list for the history. You cannot rename a contract from the target branch this way. The merge check still requires its original path.
- With no previous list or Git history, Verdict checks the contracts it finds. A standing contract alone is valid. An explicit `--contract FILE` limits the result to the selection. A historical `show --commit` uses the contracts from that commit.
- For a merge, use `run --all --base REV`. The specified revision supplies the required contracts for that run. Only a trusted reviewer should approve and freeze a higher version.

## Decision tables

Suppose tests confirm two allowed requests. They can still miss a request that
selects a team account with permission denied. A decision table lets you check
the rule for all inputs to the table. Keep separate tests for the application.

The contract author first confirms the accepted decision and records its exact
revision. Convert each unambiguous rule to a condition and an expected result,
or to a prerequisite for selecting an output. Review the direction of the rule.
"If allowed" and "only if allowed" impose different requirements.

Save this example as `decision-v1.json`.

```json
{
  "id": "account-selection",
  "revision": "r1",
  "standing": "accepted",
  "rules": [
    {"id": "empty", "claim": "Use the team account on an empty connection if permitted.",
     "when": {"connection": "", "teamAllowed": true}, "expect": {"account": "team"}},
    {"id": "permission", "claim": "Only use the team account with permission.",
     "if_output": {"account": "team"}, "requires": {"teamAllowed": true}}
  ]
}
```

Save the application's decision table as `table.json`. The first matching row
selects the complete output. A default is required.

```json
{
  "rules": [
    {"when": {"connection": ""}, "then": {"account": "team"}}
  ],
  "otherwise": {"account": "none"}
}
```

```sh
verdict derive decision-v1.json --contract .verdict/contract.toml
verdict prove decision-v1.json table.json --json
```

The first rule passes. The second fails for `{"connection":""}`. Permission is
absent. Add `"teamAllowed":true` to the table row's condition and repeat the
check. Changing the requirement would conceal the error.

To draft a new version from a TOML contract, use a separate output destination.

```sh
verdict derive decision-v1.json --model table.json --contract .verdict/contract.toml --format toml > proposal.toml
verdict extends .verdict/contract.toml proposal.toml
```

`derive` reads a structured decision. The author must verify the authority and
meaning of its text. The local declaration of acceptance supplies no credentials.
`--json` lists possible existing checks. Inspect what each check actually tests.
The TOML draft retains the previous checks, increases the version and leaves the
new author's identity open. Conflicting rules and duplicate IDs stop generation.
If an existing check covers a rule, resolve that match before adding checks.
Review the draft, identify its author and obtain approval before adopting it.
Nothing runs, freezes or changes the old contract during derivation.

Track both inputs under the project root. Use a new decision filename for each
approved revision. Freezing pins the decision bytes. The table may change with
the application. The runner checks the tracked bytes in process and records a
separate result for each rule. Use `verdict status --format full` to inspect the
counterexample or `verdict status --json` for the evidence. A supported rule
says nothing about code that bypasses the table or computes its inputs incorrectly.

### What the verifier checks

Conditions match subsets of fields by exact value. Missing, null, false, zero
and empty strings differ. A forward rule requires the exact output object.
A prerequisite applies to every output matching the given fields. Each file
supports up to 128 rules and 1 MiB. Each object of fields supports up to 32
unique keys with strings, booleans, null or safe integers. Nested conditions,
arithmetic, loops and arbitrary programs are outside this model.

For each table row the verifier combines the rule's input conditions with
the row's conditions and evaluates the table in order. It also checks the
rule's conditions alone for the default. Removing other fields from a failing
input cannot enable an earlier equality test. The same row still matches,
its output is constant, and a missing or wrong prerequisite stays unsatisfied.
Thus these representatives suffice for all inputs under these assumptions.
The case count records evaluations, including possible repeats.

`prove` exits 0 if every selected rule holds, 1 for a counterexample, 2 if a
required output is unreachable and no rule failed, and 3 for invalid input.
An unreachable output needs evidence. It cannot establish a guarantee.
`--json` includes the decision revision, digests, method, assumptions and limits.
The model check does not authenticate the decision or certify the application.

## Discover changes

Use two trusted, repeatable programs that read one JSON value from standard input. No contract or collection script is required. The programs run with your permissions. Use safe examples and a disposable environment. The programs can change files and access the network.

```sh
verdict discover ./before ./after
verdict discover ./before ./after --seed example.json --json
verdict discover ./before ./after --capture-exit --seed example.json -- status --input -
```

Without a seed, Verdict tries 12 common JSON values. With one example, Verdict tries up to 48 distinct inputs including the original. It changes one value at a time. It can remove a field, empty a string, change a number or repeat an item. For example, if the original input is `{"connection":"personal"}`, one generated input is `{"connection":""}`. The earlier program might select no account. The new program might select the team account. Ask which result is required before adding a check.

Each program runs twice for each input. A run must succeed and print a nonempty JSON object. Missing or inconsistent results are unresolved. Use exact integers in the [comparison range](#compare-behavior). With `--capture-exit`, Verdict compares exit codes and UTF-8 standard output, including nonzero exits. It discards standard error. Arguments after `--` go to both programs.

The seed limit is 16 KiB. Each run has 5 seconds and 64 KiB of output. The whole comparison has 90 seconds. If `limit_reached` is true, use a smaller example to try more variations of the fields that matter.

With `--json`, each entry in `proposals` refers to a stable difference by its zero-based `example_index`. It includes the input, the changed fields on both sides, absent fields and a question. An absent field differs from a field with a null value. Check the existing requirements first. A difference can uncover a defect or suggest a new requirement. Discovery never edits a contract or approves an outcome.

Exit 0 means all sampled inputs have repeatable results. They can differ. Exit 2 means some results are unresolved. Exit 3 means an error. The sample cannot prove that two programs behave alike on all inputs.

For a review runner, `--revisions BASE HEAD --attach` writes the comparison to the empty regular file named by `VERDICT_REVIEW_OUTPUT`. Use a single writer. The report can contain inputs and outputs. Share only public data. The limit is 64 KiB. The caller must supply the full commit IDs and verify which builds they identify.

## Compare behavior

```sh
verdict compare before.json after.json
verdict compare ./old ./new --probe ./observe --json
```

Use the first command for saved observations. Use the second command to collect observations from two versions. Neither command needs a contract, a database or a service.

### Use a program to collect results

The probe is an executable file that you supply. Verdict calls it twice for each version. It passes the version as one argument. This argument can be a file, a directory or a revision name that your probe understands. The probe selects the inputs. Use the same inputs each time.

For example, this probe reads a JSON catalog that maps each target name to a revision. Save it as `observe` and make it executable.

```python
#!/usr/bin/env python3
import json, sys

with open(sys.argv[1], encoding="utf-8") as f:
    catalog = json.load(f)
print(json.dumps([
    {"input": target, "output": {"revision": revision}}
    for target, revision in catalog.items()
]))
```

If one file contains `{"linux":"a"}` and the other contains `{"linux":"b"}`, the comparison shows the change for Linux. To compare two programs, have the probe run each program on the same files. Include each result that matters in the output. For example, you can record a count and the displayed rows separately.

Run only trusted probes against safe test data. The probe can access your files and environment. It can have side effects. Verdict removes its own environment variables. It does not provide a sandbox. Each invocation must finish within 60 seconds and write one JSON array to standard output. A nonzero exit stops the comparison. Record a program's expected failure as a field in the output if it is part of the test.

### Use saved observations

Each file contains one capture. Captures, cases and probe samples must be named JSON objects. Arrays are valid as inputs or nested values. For example, save this object as `before.json`.

```json
{
  "artifact": "build-42",
  "environment": "local",
  "adapter": "catalog-v1",
  "cases": [
    {"input": "linux", "observations": [{"revision":"a"}, {"revision":"a"}]}
  ]
}
```

Use the same adapter and environment for the other file. These labels describe the capture. Verdict cannot authenticate the producer of a saved file. Each file or probe result can contain up to 16 MiB of JSON. Use unique object keys and one case per input. Use integers from -9007199254740991 to 9007199254740991 for numbers. For fractional measurements, select a smaller unit.

### Read the comparison

Inputs match by JSON value. Object key order does not matter. Array order matters. Each input must have two or more identical, nonempty output objects on each side. Otherwise the input is unresolved. Stability applies to the entire output object. Exclude incidental timing values from the compared fields. Keep them in separate evidence if needed. A missing field differs from a field with a null value.

The text report shows up to five different pairs of before and after values. Each count applies to that pair of changed fields and values. Changes in the same fields can have different causes. The JSON report includes every changed input and groups them by field names. Each group has a zero-based `example_index` in `differences`. The shortest array input comes first for example selection. The length of the JSON breaks ties.

Exit 0 means the comparison is complete. Exit 2 means at least one input is unresolved. Exit 3 indicates an error. A difference alone cannot establish a defect. Use an approved requirement to determine the correct behavior. If the requirement is missing, get a decision before you add a test to a new contract version.

### Read comparisons in a saved review

When a saved change supplies `verdict.behavior`, `verdict status --input review.json` summarizes each comparison. Add `--format full` for individual inputs and results. With `--json`, the status contains the structured comparisons. Each comparison lists the base and reviewed revisions in `subjects`, the counts, the differences and any unresolved inputs. The reader omits a comparison for other revisions. An absent comparison gives no information about changes in behavior. Comparisons do not change the decision.

### Recheck a stored decision

When the CLI reads a full record, it checks the stored definition against the project contract. It requires one result for each obligation, including optional ones. It checks the cited evidence against the obligation, producer, revision and environment. It checks the decision against the results. An inconsistent record gives an error. A failed optional obligation can still be part of a valid acceptance.

A standalone saved status has no independent list of expected obligations. The reader checks internal consistency. A pass with duplicate obligation IDs or only explicitly optional rows is invalid. Older results can omit the mandatory flag. Use `verdict show` with the trusted contract and the files under review for a release decision.

## Release requirements

A general requirement can check that the program returns the value in the selected catalog. A release requirement can check that the catalog contains the approved revision for one release. Use the existing fields on that obligation.

```toml
applicability = "release"
scope = "2026.12"
```

The default applicability is `always`. Use `validate` to see release requirements before you freeze the contract. The Markdown reports for `run` and `show` identify these requirements. Use `status --format full` to see their scope. The fields are frozen. A failed mandatory check always rejects the change. No check expires automatically.

To use a release test only on a release, keep its contract outside the standing and change contracts. Freeze and run both contracts for the release. Use [several contract files](#several-contract-files). Keep the general test in the standing contract.

## Record a repair

```sh
verdict run --fixes 12
verdict rate
```

Use the earlier accepted verdict number when you know which work this change corrects. Use one contract and a persistent store. The service must support correction links. A remote caller needs permission to record outcomes.

A passing run declares a repair. A failed or undecided run records no link. A declaration alone cannot demonstrate that a defect went away. For that, reproduce the failure on the earlier files and the pass on the new files with the same input, expectation and comparable environments.

The verdict and the declaration are separate writes. If the link fails or its response is lost, use the exact verdict numbers in the diagnostic. For example, if verdict 23 declared a repair of verdict 12, retry just that link.

```sh
verdict outcome 12 boomerang --corrected-by 23
```

Use the same store or server and tenant. This command never reads the project or runs its checks. An identical retry confirms a saved declaration even if a recheck has replaced a verdict. A new link requires both verdicts to be current. Running `run --fixes` again can judge edited files and declare a different repair. The retry option cannot be combined with `clean`, `--cites` or `--note`.

## Read the Boomerang Rate

```sh
verdict rate
verdict rate --last 1
verdict rate --window-days 30
```

The first line gives the percentage of accepted file sets without a reported correction. This includes file sets with no follow-up. For one file set, the report gives the dates relative to acceptance. The JSON rate uses the fraction **with** a reported correction. It includes the latest 50 by default, even if you just accepted them. Each file set counts once per contract version across environments. The report gives the range of ages since acceptance. With `--last 1` you see the age of the latest file set.

For example, if 2 of 50 came back, 10 had a clean check and 38 had no follow-up, the text shows 96% without a reported correction. The JSON rate is 0.04. Coverage is 24%. The 38 unknowns stay unknown as they age. A correction takes precedence over a clean check. The separate history counts all correction reports, including those on replaced verdicts.

Use `--window-days 30` to select the latest file sets at least 30 days old. The [follow-up report](how-it-works.md#follow-up-at-a-specific-age) evaluates evidence at day 30. The rate for those files includes later corrections too.

In `rate --json`, read [`so_far`](server.md#rate-since-acceptance) for the current result. The top-level `rate` still defaults to a seven-day minimum age for compatibility. Use `--window-days 0 --json` for current counts on older servers that omit `so_far`. The CLI also requests zero days for the default text view. Older servers cannot show the timing of individual reports.

## Comparing two versions of a contract

`verdict extends OLD NEW` says whether the contract in NEW only adds to or tightens the contract in OLD. A tightened contract can then be let through by a script, and a loosened one sent to a person. OLD and NEW are each a TOML contract file or [a Markdown document](#a-contract-inside-a-markdown-document) that holds one (a name ending in `.md`). By default the command reads only the two contracts. No comparison runs a check or needs a store.

For a review, supply both project directories. Give the earlier directory first. Use the same two revisions as the contract files.

~~~sh
verdict extends old.toml new.toml --roots ./before ./after --json
~~~

Verdict reads every file listed by each contract. It uses the same path and content checks as a freeze. If a retained file has different contents, the report identifies the check and the file. A change to an obligation’s stated limits also needs review. Both give exit 1, even if the claim stays the same. A missing or unreadable file gives exit 3. Use trusted snapshots. The command cannot identify undeclared dependencies, establish that the directories came from particular commits or decide if two different tests cover the same cases.

```text
$ verdict extends v1.toml v2.toml
my-project/main v2 extends v1: adds 1 obligation (no-secret-in-logs) and 1 check (log-redaction)
$ verdict extends v1.toml v3.toml
obligation `tests-pass`: `claim` changed
check `tests`: `expect` was removed
```

NEW extends OLD when all of this holds:

- **One contract:** both have the same `project` and `thread`. Otherwise they are not versions of one contract, which is an error (exit 3).
- **A higher version:** NEW's `version` is higher than OLD's. Two files that hold the same contract, with the same `version` and every field equal once the defaults are filled in, also exit 0, as `the same contract`. A contract that changed with the same or a lower `version` does not extend OLD (exit 1).
- **Every obligation of OLD is in NEW,** under the same `id`, and demands what it did (the table below).
- **Every check of OLD is in NEW,** under the same `id`, and runs and passes as it did (the table below), whether or not an obligation names it.
- NEW may add any obligations and checks. A renamed `id` is one obligation or check that went missing and one that was added, so it does not extend OLD.

| Field | A new version | Why |
|---|---|---|
| obligation `claim`, `falsifier`, `acceptance_rule`, `applicability`, `scope`, `required_coverage` | must be unchanged | They are the words that say what a pass proves, when it applies and how much evidence is enough. |
| obligation `kind` | must be unchanged | It says what the obligation is about. It never changes a verdict, but kinds organize coverage, so a relabeled obligation counts as covering something else. |
| obligation `check` | must be unchanged | It names the check whose result is the obligation's evidence. |
| obligation `mandatory` | may go from `false` to `true`, never back | Only mandatory obligations block a verdict. |
| obligation `origin`, `limitations`, `decision_ref` | may change | They say where the obligation came from, what its evidence does not show and which decision it enforces. No verdict reads them. |
| check `run` | must be unchanged | It is the command that runs. |
| check `expect` | must be unchanged; one may be added where there was none | A pass must print it, so adding one only makes a pass harder. |
| check `files` | every file listed stays listed; more may be listed | A listed file is frozen with the contract, and `run` refuses when it changed. Dropping one lets it change unseen. |
| check `inputs` | may cover more, or be removed; never cover less, and never be added to a check that had none | While its inputs are unchanged a check's recorded pass is reused instead of running it, so fewer inputs mean it runs less often. A check without inputs runs every time. A folder covers everything under it. |
| check `timeout_secs` | may change | A check that times out could not run, which stops the run with exit 3 and is never a pass or a fail. |
| `parallel` | may change | It says whether the checks may run at once, not what passes. |
| `author`, `decision_refs` | may change | They are labels. |

- **Without `--roots`, listed files are compared by path only.** A matching name gives no information about the contents. The rules in the table describe this default comparison.
- Nothing else at the top of a contract file changes what passing means: fail-fast and the environment are given to `run`, not written in the contract.
- **Output:** when NEW extends OLD, stdout has one line: `PROJECT/THREAD vN extends vM: adds …`, with how many obligations and checks were added and their ids, then `; tightened: …` naming what became stricter, if anything did. When it does not, stdout has one line per reason, in OLD's order, each naming the obligation or check by its `id` and what changed or is missing. `--format json` prints the same facts as one object: `extends`, `same`, `project`, `thread`, `old_version`, `new_version`, `added_obligations`, `added_checks`, `tightened` and `reasons`, the last two as lists of `{"on", "id", "what"}` with `on` one of `obligation`, `check` or `contract`.
- **Exit codes:** 0 when NEW extends OLD, 1 when it does not, 3 for an error: a file that cannot be read or is not a valid contract, or two contracts for different projects or threads. An error is one message on stderr that names the file, with nothing on stdout.

## Checks

- A check runs as `sh -c <run>` in the project directory, in a session of its own. `sh` is the first one in a PATH directory that is absolute and outside the judged files, so the files being judged never supply it. The judged files are everything under the nearest folder above the project whose `.git` is a repository, as git finds it (an empty `.git` folder does not count, and the search stops at `GIT_CEILING_DIRECTORIES`), else the project directory.
- Checks run one at a time unless the contract says `parallel = true` ([above](#the-contract-file)); `--jobs` and `$OSS_VERDICT_JOBS` do not change that. With `parallel = true` they run concurrently, at most N at once: N is `--jobs N` (`-j N`), else `$OSS_VERDICT_JOBS`, else the number of CPUs, but no more than one per 2 GiB of the memory the run may use, and at least 1. The CPUs are those the process may use, so a container's CPU limit counts. The memory is the lowest of the cgroup limits on the run's cgroup and its parents (cgroup v2's `memory.max`, cgroup v1's `memory.limit_in_bytes`) and physical memory, which is all there is on macOS and Windows. `--jobs` and `$OSS_VERDICT_JOBS` are used as given. Either must be a whole number, 1 or more; anything else, an empty value included, stops the run with exit 3, whatever the contract says. Each check's `timeout_secs` counts from its own start.
- Without `parallel = true`, checks start in the order the obligations name them. With it they start longest first, so the longest check never waits behind shorter ones for a free slot: `run` reads how long each check took when it was last recorded for this contract, in the store or service the run records to, for any files in any environment (the `duration_ms` of its latest evidence). Checks with no recorded time start first, in the contract's order, and checks that took as long, in whole seconds, keep that order. So the first run of a contract, and every run with `--store memory`, starts them in the contract's order. Only the starts change: evidence is recorded in the contract's order either way.
- So the checks of a contract that says `parallel = true` must be independent: no shared ports, temporary files or other state that one check changes while another uses it. A check runs beside others, and another check can see the files it changes while it runs, such as build output in an ignored folder. If your checks cannot run together, leave `parallel` out of the contract: they then run one at a time wherever it is run. Passing `--jobs 1` is not enough, since the next run may not pass it.
- How many checks the run allowed at once is on the record: 1 without `parallel = true`, else N, or the number of checks that ran when there are fewer. Each piece of evidence has it as `jobs` in its observation, and when it is above 1 the verdict has a limitation saying the checks ran up to that many at a time.
- **Fail-fast** is off unless you turn it on: `--fail-fast` (or `--fail-fast=true`), else `$OSS_VERDICT_FAIL_FAST` set to `1` or `true`. `--fail-fast=false`, `0` and `false` turn it off. The flag takes a value only after `=`, and when it is given the variable is not read. Any other value, an empty one included, stops the run with exit 3 before any check runs.
- With fail-fast, once a check behind a mandatory obligation fails, which makes the verdict reject whatever the other checks find, the checks still running are killed with their process groups and no more start. The attempt and the evidence of the checks that ended are recorded as usual. The obligations of the checks that did not run have no evidence, so they are `unknown`, and a limitation on the verdict says the run stopped early and names those checks. The run rejects (exit 1). A fail behind only optional obligations never stops it, and nothing is said when no check was left to stop. A check that could not run still stops the run with exit 3; if it and a mandatory fail end together, whichever the run sees first decides.
- A fail-fast reject stands for its files, contract and environment, like any verdict, so the checks it stopped never run on those files. To see every failure, run without `--fail-fast` first, or change the files. Fail-fast suits an agent's own loop, where the first failure is enough to go back to work. A gate's run should not use it, so its verdict weighs every check.
- A directory counts as inside the judged files when its path as written or its real path (links resolved) is under them.
- The check's PATH keeps every absolute directory, in order, and drops relative ones, which would be read in the project. The verdict lists dropped entries as a limitation, and a check whose command is not found names them. So a check's other commands may come from PATH directories inside the files, such as an activated `.venv` or `node_modules/.bin`; the verdict then lists those directories as a limitation.
- What is trusted: the programs in PATH directories outside the files; your system and global git config (wherever `GIT_CONFIG_SYSTEM` and `GIT_CONFIG_GLOBAL` point) and command-line git config (`GIT_CONFIG_COUNT` with `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>`, or `git -c`); the in-project PATH directories the verdict lists; and the repository's own `.git` (see [the artifact](#the-artifact)).
- **Pass:** exit 0, with the `expect` text in its output when one is set. **Fail:** any other exit, including a crash.
- A pipeline's status is its last command's, so set `expect` when an earlier stage could fail unseen.
- **Could not run:** the command cannot start, is not found or not executable (126, 127), times out, or is stopped by SIGHUP, SIGINT, SIGKILL or SIGTERM (129, 130, 137, 143). The cause may be the files or the machine, so nothing about the files is recorded: fix it and run again. Any check stops the run this way, even one behind an optional obligation: the checks still running are killed at once, no more start, and the error names the check that could not run.
- **Out of memory:** on Linux, `run` reads how many processes the kernel has killed because memory ran out (OOM kills) in its own cgroup, before the first check starts and after the last one ends. A wrapper turns such a kill into an ordinary exit status (cargo exits 101, make 2), and a pipeline can hide it, so a check's result would say nothing about the files. If the count rose while the checks ran one at a time, the run stops with exit 3 and records nothing, whatever the checks found, even with fail-fast and before the files are compared; the error gives how many processes were killed and suggests a machine with more memory. The count is cgroup v2's `memory.events`, else cgroup v1's `memory.oom_control`, else, in the root cgroup, `/proc/vmstat`. This detection is Linux-only: on macOS and Windows, or where no count can be read, a check whose process was killed for lack of memory passes or fails as its exit status says.
- If the count rose while more than one check was allowed at once, memory may have run out only because they ran together. Nothing has been recorded, so `run` retries: it reads the count again and runs every check again, once, one at a time, with fail-fast if it was on, and says so on stderr unless `-q`. That second attempt is the one recorded, with `jobs` 1 and no limitation about checks running at once. If memory runs out again, the run stops with exit 3 as above.
- Run scripts as commands (`./check.sh`), not through `sh` (`sh check.sh`). Every shell reports a missing command as 127; dash reports a missing script given to `sh` as 2, which is a fail.
- When a check's shell exits, its process group is killed. [On Windows](#on-windows) it is a job object. Ctrl-C (or SIGTERM or SIGHUP) kills every running check's process group, and the run exits 3.
- Without `-q`, each line a check prints, on its stdout or its stderr, is shown on stderr once it ends, after the check's id in brackets (`[tests] test result: ok`), so the lines of checks running together never mix. A last line without a newline is shown when the check ends, and a line longer than 64 KiB is shown in pieces of that size. stdout carries only the verdict, and `expect` is matched against the output as the check printed it.
- **Brief output:** with `--brief` (or `--brief=true`), else `$OSS_VERDICT_BRIEF` set to `1` or `true`, `run` shows the progress lines below and nothing a check that passed printed. For a check that failed or could not run, it shows the check's last lines once the check has ended: at most 50 lines and 16 KiB, each after the check's id in brackets, under a line that says how many earlier lines are not shown when there were more. `--brief=false`, `0` and `false` turn it off; the flag and the variable are read as fail-fast's are, and any other value, an empty one included, stops the run with exit 3 before any check runs. stdout and the records are the same with or without it. With `-q` nothing is shown either way, and with `--all` it applies to every contract's checks. It suits an agent's own loop, which then reads only what failed.
- **A failed check's last lines are kept.** `run` records them with the check's evidence, as `output_tail` in the observation, with or without `--brief`: one text of the last 50 lines the check printed, on stdout and stderr, in the order `run` read them. It holds at most 16 KiB: earlier lines are left out until the rest fits, and a single line longer than that loses its start. A check that passed has no `output_tail`, nor has a failed one that printed nothing, and nothing is kept of a check that could not run, since nothing is recorded for it. `show` prints the kept lines under the obligations ([output](#output-and-exit-codes)).
- The lines in `output_tail` are whatever the check printed, so a check must not print a secret: evidence is never changed or deleted, and whoever can read the verdict's evidence can read those lines.
- Without `-q`, `run` also shows on stderr what is running, what is waiting and for how long. These lines are plain and whole, written like check output, so the two never mix:
  - Before any check starts: how many checks will run, how many at once (1 without `parallel = true`, else `--jobs`, or fewer when there are fewer checks), and the CPUs and memory the run sees, which the default `--jobs` counts (above). When a contract without `parallel = true` has more than one check, or `--jobs` or `$OSS_VERDICT_JOBS` asked for more than 1, a second line says the checks run one at a time because the contract does not say `parallel = true`.
  - When a check starts or ends: the time since the run began, the checks running then and how many are waiting for a free slot. An end line gives the check's result and its own time, and a check that waited says for how long as it starts. While nothing changes, the same line comes again after 30 s.
  - When the checks end: the wall time and the total time checks waited for a free slot. When they waited, it says what would run more of them at once: `parallel = true` in the contract when it does not say so; else a higher `--jobs` when `--jobs` or `$OSS_VERDICT_JOBS` gave fewer than the number of CPUs, a machine with more memory when memory held the default below it, else more CPUs. When fail-fast or a check that could not run stops the run, it says it stopped; on Ctrl-C there is none.
  - When the checks run again one at a time after running out of memory at once (above): a line saying so and how many processes the kernel killed, then all of the above again for the second attempt.
  - When the files already have a verdict, no check runs and none of this is shown. None of it is recorded.

  ```text
  verdict: 3 checks, 2 at a time (2 CPUs, 4.0 GiB)
  verdict: [0.0s] build started; running: build; 2 waiting
  verdict: [0.0s] tests started; running: build, tests; 1 waiting
  verdict: [4.1s] build passed in 4.1s; running: tests; 1 waiting
  verdict: [4.1s] lint started (waited 4.1s); running: tests, lint; 0 waiting
  verdict: [6.2s] lint passed in 2.1s; running: tests; 0 waiting
  verdict: [36.2s] still running: tests; 0 waiting
  verdict: [41.3s] tests failed in 41.3s; nothing running; 0 waiting
  verdict: done in 41.3s; checks waited 4.1s in all for a free slot; more CPUs would run more of them at once
  ```

- Checks must not write into the files they judge. After the checks, the disk is walked again and compared with what was hashed before them, without asking git about the files, since a check may have changed `.git`; git is asked only which new files it ignores, and a new file a [tracked list](#trees-without-a-git-index) names counts as not ignored. A file is read again unless its status (device, inode, size, mode, and modification and change times) is exactly what it was when it was hashed and its times were at least 2 seconds old by then; a file the checks only touched is read, and passes if its bytes are the same. A file changed (or replaced by a folder) or deleted, a file put in a folder that was empty, or a new file git does not ignore, stops the run with exit 3, naming them: commit lock files and git-ignore build output. An empty folder a check creates is its output, like an ignored file: it is allowed, and the verdict names it. A file a check changes and puts back before it ends is not seen; that is out of scope.
- A check that reads git's own state (tags, `git describe`, a link into `.git`) depends on something the digest does not cover, so its result may differ in another clone of the same files.

## Inputs and reuse

A verdict is for every file of the tree, so after any change, however unrelated, every check would run again. A check can declare what its result depends on, and `run` then does not run it again while that is unchanged:

```toml
[[check]]
id = "server-tests"
run = "cargo test -p server"
inputs = ["crates/server", "Cargo.toml", "Cargo.lock"]
```

- **What an input is:** a file, or a folder, which stands for everything under it, by its path from the project directory, written with `/` and spelled as on disk. `a` covers the file `a` or everything under the folder `a`, never `ab/x`. A folder may end in `/`. There are no patterns.
- **Inputs are frozen with the contract**, as listed, so they are part of its digest and changing them needs a new `version`. `freeze` exits 3, with nothing frozen, for an input that is an absolute path, holds `.` or `..`, or is empty, and when `inputs` is not a list of strings. An input that names nothing yet is fine, since the contract is written before the work; it covers nothing until something is there. While an input names no file among the judged files, the verdict has a limitation naming it and its check, so a misspelled input shows.
- **The inputs digest.** For a check with inputs, `run` takes the entries of [the artifact](#the-artifact) that are an input or under one (each file's path, kind, executable bit and SHA-256, as the artifact digest uses them) and digests them. It records the result with the check's evidence, as `inputs_digest` in the observation. What the artifact leaves out, such as files git ignores, is not covered.
- **When a check is not run.** Before the checks, `run` reads the newest evidence recorded for each check that declares inputs, for this contract (this `version`) and this environment, in the store or service it records to. When that evidence is a pass with the same `inputs_digest`, the check is not run: its pass is reused.
- **Reuse is on the record.** For each obligation of a check that was not run, the run records new evidence for the new files. Its observation is the reused one again (the result, `inputs_digest`, and the `duration_ms` of when the check ran), with `reused_from`: the id of the evidence of the run that ran the check, however many runs have reused it since. The verdict has a limitation that names each check that was not run, and the Markdown output says `not run: reuses #N` beside the evidence. So a verdict is still for every file of the tree and weighs only its own run's evidence, one piece per obligation; it was only cheaper to issue.
- **What is never reused:** a fail; a pass from before a newer fail of the same check (only the newest evidence counts); evidence from another environment or another `version` of the contract; and evidence someone else recorded. With a service that authenticates, a run reuses only a pass recorded with its own credential.
- A check whose inputs together name no file is never reused: it runs on every run, and `show --checks` says `run` for it.
- `run --no-reuse` runs all selected checks again, even on identical files. It can issue a first decision. If a decision exists, it records a new revision with the reason `--no-reuse` and preserves the earlier evidence. A shared service requires `verdict:redo` for a revision. Use `--redo REASON` to give a specific reason for a single contract.
- When every check's pass is reused, no check runs, and `run` still records a verdict for the new files and exits with its code.
- Without `-q`, `run` says on stderr, before the checks start, how many checks are not run and which evidence they reuse.
- **Inputs are the author's promise, declared in the contract, not something verdict observes.** Nothing checks that a check reads only its inputs. A check that also reads a file outside them keeps its pass when that file changes, so declare everything the result depends on: the sources, the lock files, the scripts and the configuration the check uses. When unsure, leave `inputs` out: a check without them runs on every run. The limitation on the verdict says that the inputs were declared and not observed, so a reader knows which results were taken on trust.
- Reuse stays within one environment, so name the environment for the machine or image ([gates](ci-and-gates.md#name-the-environment-for-the-image)): a new toolchain is then a new environment, where every check runs again.

`show --checks` says what `run` would do with each check now, without running or recording anything:

```text
server-tests reuse
client-tests run
lint run
```

- Stdout gets exactly one line per check that an obligation names, in the contract's order: the check's id, a space, and one word. `judged`: these files already have a verdict in this environment, so `run` would show it and run nothing. `reuse`: `run` would reuse the check's recorded pass. `run`: `run` would run it.
- The verdict, when the files have one, goes to stderr in `--format`, and the exit code is `show`'s own: 0 with an accepting verdict, 2 with none ([exit codes](#output-and-exit-codes)).
- The words are for a plain `run` with the same `--env` and the same `--store` or `--server`. With `--no-reuse`, every check listed as `reuse` runs.
- When `run` would refuse instead (the contract is not frozen, was edited without a version bump, or lists a file that changed), no line is printed and stderr says why.
- `--checks` is about one contract and the files in DIR: with `--all`, `--commit` or `-q` it is an error (exit 3).

## The artifact

The verdict judges the project's files exactly as they are on disk, identified by a digest:

- **The files:** everything under the judged root (the git work tree holding the project, else the project directory), including `.verdict/contract.toml` itself. Every regular file and symlink and every empty folder is hashed as it sits on disk, by path, kind, executable bit (the owner's, as git records it) and SHA-256. Nothing git converts, filters, expands or caches can change the digest: line endings, filters, `ident` and the index play no part.
- **What is left out:** each repository's own `.git`, in a git work tree the untracked files git ignores (asked of the judged repository and of each one nested in it). A tracked file in an ignored folder is still hashed, and so is a file a [tracked list](#trees-without-a-git-index) names where git has no index. A project directory the repository ignores is refused, and so is a name that is not UTF-8 unless git ignores it (no entry could name it), before the checks, after them and in `show --commit`.
- Nested repositories and checked-out submodules are files like any others, and their ignored files are left out by their own rules.
- Named in the verdict's limitations: ignored files present before the checks, empty folders git doesn't track (no checkout has them, so `show --commit` finds no verdict for such files), pipes, sockets and devices, folders and files that could not be read, submodules not checked out (their folder is empty, or the index has a submodule there), Git LFS pointer files (the checks saw pointers, not content), and empty folders the checks created. A verdict from a fresh CI clone has none, unless the commit has submodules or CI checks out LFS pointers ([gates](ci-and-gates.md#a-merge-gate-on-any-git-server)).
- `git` is found like `sh`, must be 2.31 or later, and runs with a PATH of only the directories outside the files, with no hooks, no file-system monitor and no fetching. It only lists what is ignored, so nothing in the repository's config runs while the files are read. In a repository with no nested ones, `run` and `show` start it three times: for its version, for the work tree's top and commit, and for what is ignored; and once more on macOS when a name is not ASCII, to ask whether git composes names.
- **Outside git**, nothing is ignored, and nested repositories' `.git` folders are left out and named.

`show --commit REV` finds a commit's verdict without touching your work tree: REV is checked out into a private temporary folder, as `git clone` on that machine writes it (with the machine's global and system git config and the commit's own attributes, never the repository's own config or hooks), and those files are digested. A commit whose paths are one file on that file system (they differ only in case or Unicode normalization) is refused. A gate finds CI's verdict when both check out files the same way: the same OS family and line-ending settings, and in a repository with Git LFS files, both smudge them or neither ([merge gates](ci-and-gates.md#a-merge-gate-on-any-git-server)).

[How to recompute the digest](verdict-predicate-v1.md#recompute-the-subject).

### Trees without a git index

A tree unpacked from `git archive`, or copied without its `.git`, has no git index. Once it is made a repository again (`git init`, so that build output is ignored), git has no tracked files there, so it calls every file its ignore rules match ignored, also the ones the commit tracks, such as a generated file committed with `git add -f`. Those files are left out, the tree gets another digest than a checkout of the same commit, and a verdict made in one is not found in the other.

`--tracked-list FILE` on `run` and `show` (else `$OSS_VERDICT_TRACKED_LIST`) stands in for git's index: FILE lists the files the commit tracks, and a file it names is judged even when git ignores it, as a file in the index is. With the list of the commit's files, such a tree has the digest of a checkout of that commit.

```sh
git archive HEAD | tar -x -C /work/tree                                   # the commit's files, without .git
git -c core.quotePath=false ls-tree -r --name-only HEAD > /work/tracked   # the files the commit tracks
git -C /work/tree init -q                                                 # so that build output is ignored
verdict run --tracked-list /work/tracked /work/tree
```

- **Making the list:** `git -c core.quotePath=false ls-tree -r --name-only HEAD`, run where the commit is, prints what `--tracked-list` reads: the same files `git archive HEAD` writes. A file the commit keeps out of its archives (`export-ignore`) or rewrites in them (`export-subst`) is not in the tree as a checkout has it, so the digests differ whatever the list says.
- **The list:** one path per line, from the judged root (the top of the work tree), written with `/` and spelled as git prints it. Empty lines are skipped, and a `\r` that ends a line is not part of the name. A line is a name as it is: no pattern, and no quoting. Git prints a name that holds `"`, `\` or a control character in quotes, and without `core.quotePath=false` also one that is not ASCII. A line that starts with `"` is taken to be such a quoted name and is refused (below), so make the list with `core.quotePath=false`; a name that is quoted even then cannot be listed. A name that holds a newline cannot be listed.
- **What a line names:** the file or symlink of exactly that path. A line that names a folder, or nothing the tree holds, changes nothing, so the list of a whole commit works for a tree that lacks some of its files.
- **Everything else is as without the list.** A file the list does not name is judged or left out by git's rules, also in an ignored folder that holds listed files, so build output stays out of the digest. The list only adds files to the judged ones. The verdict's limitations name the ignored files that were left out, never a listed one.
- **After the checks** a listed file is a judged file like any other: a check that changes, deletes or creates one stops the run with exit 3, naming it. A check may still write ignored files the list does not name.
- **Nested repositories:** the list names paths from the judged root there too (`vendor/lib/gen.bin`), whichever repository ignores the file. A repository inside an ignored folder is not asked what it ignores: of an ignored folder, only the listed files are judged.
- **Give `show` the list `run` was given.** The list is not recorded: it only decides which files are read. A `show` without it, or with another list, digests other files, looks for another digest and finds no verdict (exit 2). The same goes for `run --all`, `show --all` and `show --checks`, and [inputs digests](#inputs-and-reuse) cover the listed files under a check's inputs.
- **Refused with exit 3, before any check runs:** a FILE that does not exist or cannot be read, an empty FILE name (in the flag or the variable), and a line that starts with `"`, is absolute, holds a `.` or `..` component or a drive, or is not UTF-8. The error names the file and the line.
- With `show --commit`, a list is an error (exit 3), from the flag or the variable: a commit is checked out with an index of its own.
- **Where it changes nothing:** outside a git work tree nothing is ignored, so the list is checked and then plays no part. In a checkout, git never calls a tracked file ignored, so the list of its commit changes nothing there either.
- The list file may lie anywhere. Inside the judged files it is a file like any other: judged unless git ignores it and no list names it.
- The [kept file hashes](#file-hashes-kept-between-runs) work with any list or none: a hash is kept per file, and the list only decides which files are read.

### File hashes kept between runs

Reading every file is most of what judging a big repository costs. So `run` and `show` keep each regular file's SHA-256 beside the status it had when it was read (device, inode, size, mode, and modification and change times, to the nanosecond), and a later run does not read a file whose status is the same in every field.

- **Where:** one file per judged root in your user cache folder, never in the project: `~/Library/Caches/verdict` on macOS; `$XDG_CACHE_HOME/verdict` or `~/.cache/verdict` on Linux. A cache folder that lies inside the judged files is not used. On Windows, which has no change time to rely on, nothing is kept and every file is read.
- **It never decides a digest:** it only spares a read whose result is known, and the digest is the same with or without it. The change time is the anchor: a program can set a file's modification time back but not its change time, so a file rewritten with the same size and the old modification time is read again. A file whose times were less than 2 seconds old when it was hashed is read again too, since a change in the same instant would not show (git's rule for racy timestamps). Git's index and its stat settings play no part.
- **A damaged cache costs only time:** a cache file that is missing, cut short, overwritten, or written by another version, for another user or for another project is ignored, and every file is read. It is replaced by renaming a new file over it, so runs at the same time do not disturb each other. Cache files not written for 30 days are removed.
- `--no-cache` on `run` or `show` reads every file and neither reads nor writes the cache.
- With `--server` (or `$OSS_VERDICT_SERVER`), `run` and `show` never read or write the cache: a verdict recorded on a service, the kind a merge gate relies on, always comes from reading every file. With a local store, the cache is trusted as far as your cache folder is: a program that can write there as you can plant a hash, so pass `--no-cache` where that matters.

## Environments

A verdict covers one contract, one set of files and one environment. An ordinary run usually returns the existing verdict. Measurements and checks with an unavailable exit code require fresh evidence. Use `--no-reuse` for a fresh run or [redo a verdict](#redoing-a-verdict) to supply a reason. A different environment has its own verdict.

The environment is `--env`, else `$OSS_VERDICT_ENV`, else the OS and architecture (such as `macos-aarch64`).

A trusted delivery controller can set `OSS_VERDICT_CHANGE` to a JSON object with string fields `project`, `thread`, `repository` and `head`. A newly recorded run then names that exact change revision in its attempt, and the service can return its verdict and cited evidence for the change. A verdict already recorded for the same contract, artifact and environment is shown as before; no new run or change association is recorded unless it is redone.

A run records in one request: its attempt, one piece of evidence per obligation and its verdict are stored together, or none of them is, and the verdict weighs only that run's evidence, never evidence stored earlier for the same files by a run that stopped part way or by an API caller. If two runs of the same files race in one environment, the first to finish records and the other records nothing, exits 2 and says another run issued the verdict first; run it again to read that verdict. If the reply to that request is lost on the way back, the run sends the same request again, a few times at most, which stores nothing twice and runs no check again, and then reports its own verdict as usual. Only when the service stays out of reach does the run exit 4; run it again then, and it shows the verdict if it was stored.

### Redoing a verdict

A reject caused by the machine, such as a flaky test, a missing tool or a database that was down, says nothing about the files. `verdict run --redo REASON` judges the same files again in the same environment:

- `--redo REASON` runs every check again and records a new revision of the verdict, with a new attempt and new evidence. REASON is the reason for the redo, in your own words (`--redo "the test database was down"`); it is recorded on the new revision, and `run` and `show` print it. An empty reason exits 3 before anything runs.
- The first verdict for a contract, files and environment is revision 1, and each redo adds one: revision 2, 3 and so on. A revision after the first names the verdict it replaced (`revises`, that verdict's id) and why (`redo_reason`). Earlier revisions stay recorded, with their attempts and evidence, and can be read by id.
- The newest revision is the one that counts, whatever it says: `run`, `show`, `show --issued-by` and a merge gate read it. A redo that rejects replaces an accept just as one that accepts replaces a reject.
- The files must already have a verdict in that environment. Without one there is nothing to redo: exit 3 before any check runs. Run without `--redo` instead.
- With `--server`, redoing needs the operation `verdict:redo` on top of what `run` needs ([operations](server.md#authentication)). `run` asks the service first and, when the token's credential lacks it, exits 3 naming `verdict:redo` before any check runs, with nothing recorded. The service checks it again when the run is recorded. A local store has no credentials, so whoever can write to it can redo.
- If two redos of the same verdict race, the first to finish records the next revision. The other records nothing, exits 2 and says another run redid the verdict first; `show` prints that newest revision.
- A redo follows every other rule of a run: a check that could not run records nothing, and the checks must not change the files.

Redoing is for whoever operates the store or the gate, not for the agent whose work is judged: an agent that could redo could retry a flaky reject until it accepts ([gates](ci-and-gates.md#redoing-a-gates-verdict)).

When an agent does the work and its spans reach a service that [reads traces](how-it-works.md#traces), pass its trace thread with `--trace-thread ID` (or `$OSS_VERDICT_TRACE_THREAD`): its spans' `verdict.thread.id`, else their `gen_ai.conversation.id`. Record the run to that service (`--server`, or its Postgres with `--store`). A correction that agent's traces later mark as coming after acceptance then becomes a boomerang on this verdict. The thread is recorded only when the run records an attempt; a reprinted verdict keeps the thread of the run that made it.

### Model and harness

`verdict run --model NAME --harness NAME` records what did the work being judged: the model, and the harness, which is the agent or tooling that drove it (`--model large-2 --harness my-agent/1.4`). Each is a label of your choosing, and either may be given alone. Without the flag, `$OSS_VERDICT_MODEL` and `$OSS_VERDICT_HARNESS` are read; a flag wins over its variable, and a variable that is unset or empty gives no label.

- The labels are recorded on the attempt the run records, without the whitespace around them (` x ` and `x` are one label) and otherwise as given: the model as the attempt's `model_version`, the harness as its `toolset_version`. A run given neither records an attempt without them, and prints what it always did.
- What is left of a label must not be blank, be longer than 200 bytes or hold a control character (a tab or a newline inside it, say). One that does stops the run with exit 3 and one line, before any check runs and with nothing recorded.
- In Markdown, `show` prints them in an Attempt row under the Verdict row, such as ``| Attempt | model `large-2`, harness `my-agent/1.4` |``, with only the label that was recorded when there is one, and no row when there is none. The row also holds the [kind, cost and duration](#kind-cost-and-duration) when the run recorded them. `run` does not print the row. `--format json` prints the verdict record, which does not hold the labels: they are on the attempt, whose id is the second word of the verdict's `runner_id` and the `attempt_id` of its evidence, and a service returns it from `GET /v1/attempts/{tenant}/{id}`.
- A verdict keeps the labels of the run that made it. When `run` reuses an existing verdict in the environment, it reprints it and records nothing, so a model or harness given to that run is not recorded, and the run says so on stderr: the labels shown are the first run's. Only a [redo](#redoing-a-verdict) records a new attempt for the same files, with the labels given to it, or none.
- A run that [reuses](#inputs-and-reuse) a check's pass still records its own attempt, with its own labels: they say what did the work on the files this run judges, not what ran the reused check.
- Checks do not see the labels: `OSS_VERDICT_MODEL` and `OSS_VERDICT_HARNESS` are taken out of their environment like every other `OSS_VERDICT_*` variable ([below](#where-records-are-kept)).
- With `run --all`, every contract's attempt gets the labels. `verdict rate --by model` and `--by harness` count attempts by them ([counting attempts by label](#counting-attempts-by-label)).

### Kind, cost and duration

`verdict run --kind TEXT --cost-usd NUMBER --duration-secs NUMBER` records what the work being judged was and what it took: the kind of work, a label of your choosing (`--kind fix`), what it cost in US dollars (`--cost-usd 0.25`) and how long it took in seconds (`--duration-secs 90`). Any of them may be given alone. Without the flag, `$OSS_VERDICT_KIND`, `$OSS_VERDICT_COST_USD` and `$OSS_VERDICT_DURATION_SECS` are read; a flag wins over its variable, and a variable that is unset or empty gives nothing.

- They are recorded on the attempt the run records, beside the model and the harness, as its `kind`, `cost_usd` and `duration_secs`. A run that rejects records them too: a reject is an attempt like any other.
- The kind is a label with the same rules as the model's. The cost and the duration must be numbers of 0 or more, such as `0.25` or `12`; anything else (`-1`, `inf`, `12s`) stops the run with exit 3 and one line, before any check runs and with nothing recorded.
- `show` prints them in the Attempt row, such as ``| Attempt | model `b`, kind `fix`, cost_usd `0.2`, duration_secs `12` |``. `GET /v1/attempts/{tenant}/{id}` returns them as numbers.
- As with the model and the harness, a verdict keeps what the run that made it recorded, and checks do not see these variables.
- A store set up by an earlier version gets the new fields when it is next opened; the attempts it already holds have none.

### Counting attempts by label

`verdict rate --by model`, `--by harness` or `--by kind` counts the attempts started in the last `--since-days` days (default 30, 1 to 3650), one row for each value of that label, with the attempts that have none counted as `(none)`. Each row says how many attempts there were, how many a verdict accepted and how many it rejected, how many accepted ones came back (their verdict has a boomerang [outcome](how-it-works.md#outcomes-and-the-boomerang-rate)), and the total cost and duration recorded on them.

- It counts attempts, not pieces of work: two runs of the same files under different models are two attempts. `--last` and `--window-days` are for the Boomerang Rate and do not go with `--by`.
- An attempt counts as accepted or rejected by the verdict its own run issued, whether or not that verdict was redone since. Attempts recorded by an earlier version, or through `POST /v1/attempts` with no run, are counted with neither.
- `--json` prints `{"by": "model", "since_days": 30, "groups": [{"key": "...", "attempts": 2, "accepted": 1, "rejected": 1, "boomerangs": 1, "cost_usd": 0.21, "duration_secs": 12.0}]}`, the groups ordered by key with `(none)` last. A service reads the same from `GET /v1/metrics/attempts`, and one from before this version answers that it cannot count attempts by label yet (exit 3).

## Where records are kept

| Store | How to choose it |
|---|---|
| One SQLite file, `verdicts.db`, in your user data folder | The default. `~/Library/Application Support/verdict` on macOS; `$XDG_DATA_HOME/verdict` or `~/.local/share/verdict` on Linux; `%LOCALAPPDATA%\verdict` on Windows |
| Another SQLite file | `--store sqlite://PATH` |
| A Postgres database | `--store postgres://…`. Tables live in the `oss_verdict` schema, so a project's existing database can host them. A URL with a password goes in `$OSS_VERDICT_STORE` |
| Nothing kept | `--store memory` |
| A running [`verdict-server`](server.md) | `--server URL` |

- Nothing is written into the project, and a store inside the judged files is refused.
- `--store` defaults to `$OSS_VERDICT_STORE`, and `--server` to `$OSS_VERDICT_SERVER`. Setting both is an error.
- With `--server`, the CLI sends the token in `$OSS_VERDICT_TOKEN` as `Authorization: Bearer <token>`, if it is set and not empty. There is no flag for it, since a command line is visible to other processes, and a `--server` URL with a user or password is refused. For the same reason `run` refuses a `--store` URL with a password (`user:password@`, or a `password` parameter) with exit 3, before anything runs: give that URL in `$OSS_VERDICT_STORE` instead. A token starts with `ovt_` and is 32 to 4096 bytes, with no whitespace around it; the CLI refuses any other before sending a request, and says how to make one ([making a token](server.md#authentication)). A store in this process (the default SQLite file, `sqlite://`, `postgres://` or `memory`) needs no token and never reads it. What each command needs the token's credential to allow is in [the server's operations](server.md#authentication).
- With `--server`, `run` first asks the service whether it can record a run in one request (`GET /health` lists `runs` in `features`). A service too old for that is refused with exit 3 before any check runs, and nothing is recorded: upgrade the service, then run again. Upgrade a service before the CLIs that use it. An older CLI keeps working with a newer service.
- `run` and `freeze` first ask the service who the token belongs to (`GET /v1/whoami`). When its credential lacks an operation the command needs (for `run --redo`, that includes `verdict:redo`), is for another organization, or is bound to environments that do not include `--env`, they stop with exit 3 before running any check, and nothing is recorded.
- Anything the service sends back is shown with the token replaced by `[OSS_VERDICT_TOKEN]`.
- Every variable whose name starts with `OSS_VERDICT_` (`OSS_VERDICT_*`: the token, the store's URL and the rest) is taken out of every check's environment; the run itself still reads them. Other variables, such as `PGPASSWORD` or `DATABASE_URL`, are left for the checks. That is not a boundary on a shared runner, where a process can read its parent's environment: see [where the token lives](ci-and-gates.md#where-the-token-lives).
- In `sqlite://~/…`, `~` is your home directory: `$HOME`, else `%USERPROFILE%` on Windows. Without either, it is refused.
- `--tenant` (or `$OSS_VERDICT_TENANT`, default `local`) names the organization. With a service that authenticates, it must be the token's: the `tenant_id` of its credential.
- The command never reads `$DATABASE_URL`, which usually belongs to your application.
- Errors name what failed and how to fix it, never a password.

## Status

Use `status --format full` to read a requirement’s failure condition and declared limits, including for a pass. In JSON these are `falsifier` and `limitations` on the obligation when supplied. A bound or assumption still applies after a successful run. Saved reports may omit this information.

`verdict status [DIR]` reads one contract and the verdict for the current files and environment. It runs no checks. Use the same `--contract FILE`, `--env`, `--tenant`, `--store` or `--server`, and `--tracked-list` as the run.

```sh
verdict status
verdict status --format full
verdict status --format json
verdict status --input change.json --format full
```

The short view lists obligations that need attention and counts passes. `--format full` includes passes, origins and evidence. The order is Fixing, Failed, Needs evidence, Running, Not run, Passed. Within a group the contract order holds. Only an explicit report of work in progress puts a failure under Fixing.

Local status uses the frozen claim, the obligation's `decision_ref` or origin, and only evidence the verdict cites. It marks optional obligations, which never decide the verdict. The run identifies the artifact by its digest and environment. A checked-out commit can have uncommitted changes, so `current_commit` can be present while `commit` is null. A missing contract shows No contract. A file without a frozen version shows Contract not frozen. Both cases keep the JSON value `no_contract`. A draft has a contract label and `locked` set to `false`. A change to the contract or a file pinned by it shows Out of date. Other files with no matching verdict show Not run.

`status --format json` prints the grouped status object. Use `show --format json` for the stored verdict record. `status --input FILE` (or `--input -` for stdin) displays a saved status object or one change from an MCP tool result's `structuredContent`. It reads no project or store and follows no links. The detailed view includes any supplied screenshots, merge information and settings. The proposed actions describe requests from the service. The CLI cannot run those commands.

For a saved change with `headSha`, a pass requires both `run.commit` and `run.current_commit` to match that head. A mismatch or missing commit makes the pass invalid. A standalone pass must identify the checked files. Supply matching, nonblank `run.commit` and `run.current_commit` values. For local work without a commit, use `run.artifact_digest` with `sha256:` and 64 hexadecimal digits. A digest cannot override a mismatch between commits.

The local contract's `author` is a declaration. Local JSON records it as `contract.declared_author` and leaves `contract.written_by` null. A name in a saved file cannot prove who wrote, approved or evaluated a contract.

The detailed local view points to `verdict show` when a failed check has captured output. Use the same contract, store and environment. Status exports omit the output itself.

Status exits 0 for Passed, 1 for Failed or Merged with failures, 2 for an undecided state including Out of date, 3 for an error or invalid input, and 4 for Unavailable. With `--input` the exit code describes only the saved data. Use [`show --issued-by` for merge gates](ci-and-gates.md#a-merge-gate-on-any-git-server).

## Output and exit codes

`--format markdown` (the default) is for people, terminals and GitHub; for a verdict that was redone it has a Revision row with the revision, the verdict it replaced and the reason, and from `show`, an Attempt row with the [model and harness](#model-and-harness) of the run that made it, when that run gave any. `--format json` prints the stored record, with `revision`, `revises` and `redo_reason`. `--format in-toto` prints an [in-toto Statement v1](verdict-predicate-v1.md) about the judged files, ready to be signed.

In Markdown, `show` also prints, under the obligations, the last lines each failed check printed (the `output_tail` [kept with its evidence](#checks)), each check's in a fenced block. `run` prints the verdict without them: it has just shown the checks' output on stderr. In the other formats they are in the in-toto Statement's evidence, and not in the stored verdict record.

`show -q` (`--quiet`) prints nothing, on stdout or stderr, unless it fails: the exit code alone says whether the files have a verdict and what it decided. With `--all` it prints no line per contract either. `show --checks` prints one line per check instead of the verdict ([inputs and reuse](#inputs-and-reuse)).

`run` and `show` exit with:

| Code | Means | What to do |
|---|---|---|
| 0 | accept | Done. |
| 1 | reject | Fix the work and run again. |
| 2 | undecided. From `run`: another run of these files issued the verdict first, or, with `--redo`, redid it first. From `show`: these files have no verdict yet | Run again without `--redo` to read the settled verdict, or `verdict run` for a first one. |
| 3 | error, including invalid arguments, a token the service refused, and a `--redo` with an empty reason, with no verdict to redo, or without `verdict:redo`; nothing was recorded | Fix the cause and run again. |
| 4 | the store or service is unavailable | Retry. |

`extends` exits 0 when the new contract extends the old one, 1 when it does not and 3 for an error ([comparing two versions](#comparing-two-versions-of-a-contract)).

`run --all` and `show --all`, and `run` and `show` with more than one `--contract`, exit 0 only when every contract accepts and 1 when any rejects; otherwise 3 if a contract could not be judged, else 4, else 2 ([change contracts](#change-contracts)). A contract that is not frozen, a listed file that changed and a contract that `--base` misses are all exit 3, before any check runs.

A service that refuses the token exits 3 with one line saying which: there is no token (set `$OSS_VERDICT_TOKEN`), the token is unknown to the service (its SHA-256 must be a `token_sha256` in the service's credentials, which it reads when it starts), or its credential does not allow the operation it names (such as `verdict:issue`), is for another organization (the line names both, and `--tenant`), or is bound to other environments. It never exits 4 for that, since retrying cannot help.

`show --issued-by CALLER` (or `$OSS_VERDICT_ISSUED_BY`) shows a verdict only if CALLER issued it with its credential on a service that authenticates (`principal_issuer` `verdict`, `principal_subject` CALLER). For a verdict that was redone, that is whoever issued the newest revision. Any other is "no verdict issued by CALLER for these files": exit 2. A merge gate always passes it ([how a gate's verdicts are made](ci-and-gates.md#how-a-gates-verdicts-are-made)).

A check from the CLI either passes or fails, and a check that could not run stops the run, so from `run` an obligation ends up supported or contradicted, or unknown when fail-fast stopped its check. Other unknown states, and inconclusive ones, come from evidence posted through the [service's API](server.md).

## On Windows

Checks run in the `sh` of [Git for Windows](https://gitforwindows.org), so a contract means the same as on macOS and Linux. The differences:

- `sh` is the first `sh.exe` in a PATH directory outside the files, else `bin\sh.exe` of the Git for Windows install that a `git.exe` there belongs to (`git.exe` in its `cmd\` or `mingw64\bin\` (`clangarm64\bin\` on Arm), and the install has `usr\bin\sh.exe`). Without one, `run` stops with exit 3 and records nothing: install Git for Windows, or use WSL.
- `noglob` is removed from `$MSYS` for a check and everything it runs, since sh would otherwise read its command line without the quoting that keeps the run text whole.
- A check runs in a job object with a hidden console of its own, instead of a session. When its shell exits, the rest of the job is killed. Ctrl-C, Ctrl-Break or closing the console stops the checks and exits 3.
- A check's input is empty, and reading `/dev/tty` in sh ends at once, but a Windows program that reads keys from the console itself waits until the check's timeout.
- Stop a hung check with Ctrl-C in the console running verdict, or let it time out. Ending a check's process from Task Manager or with `taskkill /F` makes it exit 1, which records a fail.
- A command that crashes in a way sh cannot report (a fast fail or a stack overflow, say) makes sh exit 127, so the check could not run rather than failed. So can a Windows program that exits with a negative code, such as `exit -1` in PowerShell.
- sh keeps only the low byte of a Windows program's exit code, so a code that is a multiple of 256 arrives as 0, a pass. Set `expect` on a check whose program could exit that way.
- Write Windows paths in `run` with `/` (`C:/tools/lint.exe`), since sh reads `\` as an escape.
- sh rewrites arguments that look like Unix paths (`/x`) when it starts a Windows program. Set `MSYS_NO_PATHCONV=1` in the check to pass them as written.
- Files have no executable bit, so every file's mode in the digest is `100644`, and a project with executable files gets a different digest than on macOS or Linux.
- The default store is in `%LOCALAPPDATA%\verdict`, and `~` in `sqlite://~/…` is `%USERPROFILE%` when `HOME` is unset.

`init` detects Bun, pnpm, Yarn and npm from lockfiles and uses the test script when present. It also adds a typecheck only when a `typecheck` script exists. Review scripts: an arbitrary test script can succeed without running tests. Commit the contract and generated `.gitignore`; the default frozen state is stored in the user data directory, outside the project.

### Unavailable evidence and measurements

A check may opt into `unavailable_exit = 42` (any exit from 1 through 125). That exit records an unknown observation, while other checks continue. Reserved shell and signal exits cannot be selected. Without this field exit classification is unchanged. A mandatory failure still rejects.

A check may declare `measurement = true`. It receives a fresh `VERDICT_MEASUREMENT_PATH` for a JSON file with exactly `baseline_ms`, `candidate_ms`, `threshold_ratio`, `samples`, and `provenance` (`synthetic` or `benchmark`). The values are numeric except provenance. The check itself must compare them and return failure when its threshold is missed. If the file is missing, malformed, larger than 4096 bytes, or not a regular file, a zero exit yields unknown evidence. A genuine failure still rejects. Measurement checks omit stdout and stderr from stored evidence and exports, including on failure. Measurements are stored with passing and failing observations and included in the in-toto statement. Measurement checks always run again, including when their inputs are unchanged; a previously judged artifact with measurement or unavailable checks is revised to refresh evidence. On an authenticated server, this requires `verdict:redo`.
