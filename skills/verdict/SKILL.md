---
name: verdict
description: Prove work is done with verdict. Use when starting a task that should be checked (write obligations and freeze them before the work), before saying a task is done (run the checks and read the verdict), when a verdict rejects, and when a review, a bug report or a signal finds something the obligations missed.
---

# verdict

A **contract** lists **obligations**: claims about the work, each with a falsifier (what would prove it false) and a check (a shell command whose result is the evidence). You freeze the contract **before** the work and run it **after**. The verdict judges the exact files, in this environment:

- any mandatory obligation contradicted: **reject**;
- else any mandatory obligation unknown or inconclusive: **gather evidence**;
- else: **accept**.

States are never averaged, and optional obligations never block. These rules are fixed and versioned; everything else is yours to shape.

## The loop

The coordinator drafts the contract and asks for approval. The coding agent implements the change. If you are the coding agent, keep the approved checks fixed and report gaps to the coordinator. Only the coordinator or maintainer should freeze a new version.

Run `verdict validate` before approval. After approval, use `verdict freeze`. After the work, use `verdict run --brief` and `verdict show`. The public command includes the project and change contracts by default. Use `--contract FILE` to select only that file. For raw JSON, use `status --contract FILE --json` or `show --contract FILE --json` for each contract. Verify that the test command runs real tests. A blank Node.js test script needs a replacement command.

1. `verdict init` writes `.verdict/contract.toml` with a check that runs the project's tests (`cargo test`, `go test ./...`, `pytest` or `npm test`). For Rust and Go, whose test runners pass when there are no tests, a second check requires at least one test. For any other project it writes a check that fails until you set it.
2. Write the obligations (below). Show them to the person you work for; they approve them.
3. `verdict freeze`, before changing any code (`freeze --all` and `run --all` when the project has [change contracts](#a-contract-for-one-change)).
4. Do the work.
5. `verdict run`, before saying the work is done. Read the exit code:
   - `0` accept: done.
   - `1` reject: fix the work, then run again. Never change the contract to get an accept.
   - `2` undecided: from `run`, another run of these files issued the verdict first, so this one recorded nothing (run again to read it); from `show`, these files have no verdict yet. Evidence posted through the service's API can also leave an obligation unknown or inconclusive; the output says which.
   - `3` error: fix the cause and run again; nothing was recorded. Causes: the command line; the contract file (not frozen, or edited without bumping `version`); a file a check lists in `files` that changed since the freeze (restore it); with `--base`, a contract of the base revision that is missing or was changed without a higher version (restore it); a check that could not run (not found, not executable, timed out or killed); on Linux, a run during which the machine ran out of memory and the kernel killed a process (checks that ran at once first run again one at a time by themselves; if the error still comes, run again with more memory); checks that changed the files being judged; or a service that refused the token (none in `$OSS_VERDICT_TOKEN`, an unknown one, or one whose credential lacks the operation it names, is for another organization, or is bound to other environments); or a `--server` service too old to record a run in one request (upgrade the service). `run` and `freeze` check the token, and `run` the service, before running anything. Do not work around a refused token (with another store, say); report what it lacks.
   - `4` unavailable: the store or service could not be reached; retry.
6. `verdict show` prints the verdict again; `--format json` prints the stored record, `--commit REV` reads the verdict for a commit's files without touching your work tree (REV is checked out into a private temporary folder), and `--issued-by CALLER` counts only a verdict that CALLER issued with its token. `show --checks` prints one line per check, `ID WORD`, saying what `run` would do with it now (`judged`, `reuse` or `run`), and `show -q` prints nothing and only exits with its code.

Use `verdict status` for the project decision and a summary of each contract, `status --format full` for every obligation with its source and cited evidence, or `status --format json` for the grouped status. It runs no checks. Exit 0 means passed, 1 failed, 2 undecided (including a missing or outdated contract), 3 error, and 4 unavailable. `status --input FILE` or `--input -` displays a saved status or single-change MCP result. This describes only that snapshot. Use `show` to verify the current files. Commands marked `(proposed)` are display text only.

A saved pass with a change's `headSha` requires both run commits to match it. A historical contract cannot supply a current pass. Use `status --input FILE --format full` to check the revision of each screenshot. An unbound image has no revision. An older export can omit the revision label. The local `declared_author` is a label. Verify authorship and the time of the freeze independently.

**Keep check failures diagnosable.** Prefer running a test command directly. If you must inspect its output, print the failing test names before returning the original exit code. A shell that exits before printing captured output leaves Verdict with nothing to report. Keep secrets out of check output. Use `verdict show` with the same contract, store and environment to inspect the last lines a failing check emitted.

**For a known repair**, use `verdict run --fixes VERDICT` with the earlier accepted verdict number, one contract and a persistent store. If the repair passes, the CLI links it to that verdict. Do not infer a correction from the order of changes. Do not add a second manual outcome for the same repair. If the link fails after acceptance, retry only the declaration with `verdict outcome VERDICT boomerang --corrected-by REPAIR` using the original IDs, tenant and store. A new run can judge different files. A declaration alone cannot verify a fix. Require the same reproducible case to fail on the earlier files and pass on the new ones before using it as training evidence. Only a person can confirm a clean outcome.

**For program output**, use `--json` with `run`, `show`, `status`, `extends`, `compare`, `traces` or `rate`. Read one JSON object from standard output. Read diagnostics from standard error. Check the exit code. With `run` and `show`, select one contract. Omit `--quiet` and `--checks` from `show --json`. When `status` reports `no_contract`, look for a draft before you run `init`. If `validate` warns about the example command, replace it before you freeze.

**Report what happened since acceptance.** Use `verdict rate` immediately or `verdict rate --last 1` for the latest accepted file set. Give the correction count, sample size, follow-up coverage and unknown count. Report age and the last clean check separately. Time alone cannot confirm that work held. Use `--window-days 30` for a 30-day comparison. In `rate --json`, read `so_far` for current results. Text shows the percentage without a reported correction. It includes unknowns. The JSON rate counts the fraction with a reported correction. The top-level rate still defaults to a seven-day minimum age. Older servers can omit `so_far`. All-time history preserves reports on superseded verdicts.

**For a correction without a linked repair run**, record that it came back: `verdict outcome VERDICT boomerang --cites "<the requirement or issue it broke>" --note "<what it got wrong>"`. VERDICT is the number in that verdict's Verdict row (`1` for `#1`); `verdict show --commit <the accepted commit>`, with the same `--env`, `--store` or `--server` as that run, prints it again. Record only `boomerang`: whether work held (`clean`) is for a person to say, not the agent that did it. `verdict rate` shows how much accepted work came back.

**If your spans reach a service that reads traces**, record your runs to that service and pass your trace thread with `--trace-thread ID` (or `$OSS_VERDICT_TRACE_THREAD`): your spans' `verdict.thread.id`, else their `gen_ai.conversation.id`. A correction your traces later mark as after acceptance then counts against that verdict on its own.

**Say what did the work.** Pass `--model NAME --harness NAME` to `verdict run` (or set `$OSS_VERDICT_MODEL` and `$OSS_VERDICT_HARNESS`): the model you are, and the harness, the agent or tooling running you. They are labels, recorded on the run's attempt without the whitespace around them; `verdict show` prints them in an Attempt row. Keep each to one line of at most 200 bytes: a blank or longer one, or one with a control character, is exit 3. A verdict keeps the labels of the run that made it: running again on files that already have a verdict records nothing, whatever labels it is given. Your checks do not see these variables.

**Say what the work was and took.** Pass `--kind TEXT` (such as `fix`), `--cost-usd NUMBER` and `--duration-secs NUMBER` to `verdict run` (or set `$OSS_VERDICT_KIND`, `$OSS_VERDICT_COST_USD` and `$OSS_VERDICT_DURATION_SECS`). The kind is a label like the model; the cost and duration are numbers of 0 or more, and anything else is exit 3. They are recorded on the run's attempt, a reject's too. `verdict rate --by model` (or `harness`, or `kind`) then counts the attempts of the last `--since-days` days (default 30) per label: attempts, accepted, rejected, boomerangs, and total cost and duration; `--json` for a program.

**A verdict stands for its files in its environment.** Running again on unchanged files reprints it and runs nothing, even after a flaky failure. To be judged again, change the files or bump `version`.

**You cannot redo a verdict.** `verdict run --redo REASON` judges the same files again and records a new revision that replaces the verdict, but it is for the people who operate the store or the gate: on a service it needs the operation `verdict:redo`, which an agent's token does not have (exit 3, nothing recorded). If a reject looks like the machine's fault, not the work's (a flaky test, a missing tool, a service that was down), stop and tell a person: which check failed, what it printed and why you think the files are not the cause. Do not edit files just to get a new verdict, and do not ask for `verdict:redo`.

**In your own loop, use `verdict run --brief`** (or `OSS_VERDICT_BRIEF=1`): stderr then has the progress and, for each check that failed or could not run, its last 50 lines, and nothing a passing check printed. `verdict show` prints a failed check's last lines again: they are kept with its evidence, with or without `--brief`. So never let a check print a secret.

**In your own loop, `verdict run --fail-fast`** (or `OSS_VERDICT_FAIL_FAST=1`) stops at the first fail of a check behind a mandatory obligation: it kills the checks still running, starts no more, and rejects. The verdict names the checks it stopped, and their obligations are unknown. That reject stands for those files, contract and environment, so the stopped checks never run on them: to see every failure, run without `--fail-fast` first, or change the files. A gate's run should not use it, so the gate keeps evidence from every check.

On Windows, stop a hung check with Ctrl-C in the console running verdict, or let it time out. Ending a check's process from Task Manager or with `taskkill /F` makes it exit 1, which records a fail.

`verdict traces THREAD` shows what a thread's OpenTelemetry traces say (model calls, tokens, cost, checks, corrections), from a service that reads them. `verdict demo` shows the whole loop on a sample project. `verdict completions <shell>` prints shell completions, and `verdict skill` prints this file.

## Compare behavior

The short view shows up to five distinct changes in values. The JSON groups use field names and include every changed input. Inspect the differences before proposing a new requirement.

Use `verdict compare BEFORE AFTER --json` for two saved captures. A capture has `artifact`, `environment`, `adapter` and `cases`. Each case has an `input` and at least two identical `observations` for a stable result. Use the same environment and adapter. With `--probe PROGRAM`, a trusted executable receives one subject per call, twice per subject. It prints an array of objects with `input` and `output`. Each output is a nonempty object. Use safe, repeatable inputs. Preserve the actual result and independent expectation. Compare deterministic fields. Keep incidental timing data separate. A release can also have an independent pin.

Exit 0 means complete, 2 means unresolved inputs and 3 means an error. A difference alone does not establish a defect. Repair a violation of an approved requirement. If the intended result is unclear, show a small example and get a decision. Preserve the earlier contract.

## Writing obligations

Separate the general behavior from an exact release value. Use `applicability = "release"` and `scope = "2026.12"` for a specific release. All mandatory checks still apply. Use a separate contract file for a check that runs only on a release.

`init` already wrote a `tests` check and an obligation that the tests pass. Add an obligation for each thing the task must make true, with a check that tests exactly that: a new `[[check]]` with its own `id`, or an existing one by its `id`.

```toml
[[check]]
id = "log-redaction"
run = "cargo test redact"
expect = "test logging::tests::redacts_secrets ... ok"   # text a pass must print (matched as plain text)

[[obligation]]
id = "no-secret-in-logs"
claim = "No secret is written to any log line."
falsifier = "a configured secret appears in captured log output"
check = "log-redaction"         # the id of a [[check]]; obligations may share one
kind = "security"               # optional; see below
origin = "review_finding"       # optional; see below
decision_ref = "docs/adr/0007-redact-logs.md"   # optional; the decision this enforces
limitations = "covers the server's logs, not the CLI's"   # optional
# mandatory = true              # the default; at least one obligation must be mandatory
```

- Write the falsifier first: the observation that would prove the claim false. A check must be able to fail.
- `expect` fails a command that exits 0 without doing its work. It is plain text, so `test result: ok` still matches a run with zero tests; to require real tests, expect text only they print, such as a test's name, or keep the has-tests check `init` writes.
- A check's commands may come from PATH directories inside the judged files (the git work tree holding the project, else the project), such as an activated `.venv`; the verdict lists those directories as a limitation. Relative PATH entries are dropped, and the verdict lists them too.
- When a check runs a script, list the script in the check's `files` (paths from the project directory, such as `files = ["scripts/check.sh"]`). Listed files are frozen with the contract by their SHA-256: `run` exits 3 before any check when one has changed or is missing. Never edit a listed file after the freeze; if it is wrong, say so, and change it only with a new `version`, approved and frozen.
- A check may declare `inputs`: the files, or folders with everything under them, that its result depends on, as paths from the project directory (`inputs = ["crates/server", "Cargo.lock"]`). While those files are unchanged, `run` does not run the check again: it records the check's earlier pass again for the new files, and the verdict names the checks that were not run. Inputs are your promise, not something verdict observes, so list everything the check reads (sources, lock files, scripts, configuration), and leave `inputs` out when you are not sure: a check without them runs every time. Never narrow a check's inputs to skip it. `run --no-reuse` disables reuse of individual checks for a new judgment. It still returns an existing verdict for the same files, contract and environment.
- Run tools and scripts as commands (`mytool`, `./check.sh`), not through `sh` (`sh check.sh`). Every shell reports a missing command as 127, which means "could not run"; dash reports a missing script given to `sh` as 2, which counts as a fail.
- Commit lock files, and git-ignore build output. If a check creates, changes or deletes a judged file (tracked, or untracked and not ignored), the run stops with exit 3 and nothing is recorded.
- In a tree with no git index (an unpacked `git archive` with a new `git init`), git calls the commit's own files ignored where its ignore rules match them, so they are not judged. Pass `--tracked-list FILE` to `run` and to `show`, with FILE the output of `git -c core.quotePath=false ls-tree -r --name-only HEAD` made where the commit is: the listed files are judged as tracked files are, and the tree has the digest of a checkout of that commit.
- Checks run one at a time unless the contract says `parallel = true` at the top, which `init` writes. Keep that line only when every check is independent: no shared ports, temporary files or other state, and nothing that reads what another check writes while it runs. If checks cannot run together, remove it before you freeze, so they run one at a time on every machine, whatever `--jobs` says. It is frozen with the contract: changing it later needs a new `version`.
- Cover the ways work usually goes wrong. For each one, write an obligation, or say why it does not apply in the `limitations` of the closest obligation:
  - secrets or credentials in output;
  - unusual inputs: paths, URLs, empty values, values out of range;
  - failures that say whether to retry or to fix something;
  - the tool changing the files it judges, or missing files it should see;
  - scoping by environment and by organization;
  - what is left behind after an exit or a crash;
  - two runs at once;
  - differences between backends and operating systems;
  - assumptions about HOME, the shell or the user;
  - processes that outlive their parent;
  - tests that cannot fail.

## Kinds and origins are yours

A kind says what an obligation is about; an origin says where it came from. They organize coverage and make misses easy to find in the stored contracts, and they never change a verdict.

- Known kinds: `outcome` (the default), `preservation`, `integration`, `lifecycle`, `efficiency`, `provenance`, `authorization`, `reversibility`.
- Known origins: `explicit_user_requirement` (the default), `policy_default`, `provisional_interpretation`.
- When none fits, define your own: lowercase ASCII letters, digits and `_ - . : /`, starting with a letter, at most 64 characters. For example, kinds `security`, `data-loss`, `acme:perf`; origins `review_finding`, `bug_report`, `signal`.
- Once you have named something, reuse the same name in later contracts, so the history stays consistent.

## When something was missed

When a review, a bug report, a signal from production or your own later work finds a problem that no obligation covered:

1. Write the obligation that would have caught it: a claim, a falsifier that describes the miss, and a check that fails on the current files.
2. Give it a kind for the category of the miss (your own if none fits) and an origin for where it was found, for example `review_finding`, `bug_report` or `signal`.
3. Add it to the contract, bump `version`, get it approved and `verdict freeze`. Run once to see it reject, then fix the work and run until it accepts.
4. If the property must hold for all future work, keep its obligation in later versions of the contract.

## Changing a contract

A frozen contract never changes. To change any obligation or check, bump `version` in the file, get the change approved, and freeze again. Editing a contract to turn a reject into an accept defeats the point; say what failed instead.

`verdict extends OLD NEW` says whether a new version only adds to or tightens the old one: it exits 0 and prints what NEW adds, or exits 1 with one line per obligation or check that went missing or changed (3 for a file it cannot read, or two contracts for different projects or threads). OLD and NEW are contract files, `.toml` or `.md`; nothing is run or recorded. A new version extends the old one when its `version` is higher and it keeps every obligation and check under the same `id`, unchanged in what it demands: an obligation's `claim`, `falsifier`, `check`, `kind`, `acceptance_rule`, `applicability`, `scope` and `required_coverage`, and a check's `run` and `expect`. A check keeps every file it lists in `files`, and its `inputs` never cover less. A new version may add obligations and checks, make an optional obligation mandatory, add an `expect`, list more `files`, and change an `origin`, `limitations`, `decision_ref`, `timeout_secs` or `parallel`. Run it before you ask for a changed contract to be approved, and report exactly what it printed: an exit 1 means the change loosens the contract, which is for a person to decide.

**The next task** uses the same file, unless the project keeps [a contract for each change](#a-contract-for-one-change). Add its obligations, keep the earlier ones that still hold so they catch regressions, bump `version`, get them approved and freeze before changing code. `thread` names the line of versions; leave it as `init` wrote it.

## A contract for one change

Where the project keeps a contract per change (it has a `.verdict/changes/` folder, or the person you work for asks for one), write your task's contract there instead of editing the standing one:

1. Make `.verdict/changes/<name>/contract.toml`, with `<name>` a short name for the task. It is an ordinary contract: the same `project`, a `thread` of its own (use `<name>`), `version = 1`, and the task's checks and obligations.
2. Put the scripts its checks need beside it. Checks run in the project directory, so name a script by its path from there, and list it in `files`:

   ```toml
   [[check]]
   id = "redaction"
   run = "./.verdict/changes/redact-logs/check.sh"
   files = [".verdict/changes/redact-logs/check.sh"]
   ```

3. Get it approved, then `verdict freeze --all` before changing code. If your token may not freeze, ask a person to: until then `run --all` exits 3.
4. Do the work, then `verdict run --all`. It judges the files against the standing contract and every change contract, prints one line per contract (`local/my-project/redact-logs v1 accept`) and exits 0 only when every one accepts. The verdicts are on stderr; `verdict show --all` prints the lines again.

**Never edit or delete a merged change contract,** or a script it lists: not yours from an earlier task, and not anyone else's. Those contracts are what later work is judged by, and a gate that runs `verdict run --all --base <the target branch>` refuses work that drops one or changes one without a higher frozen version. If an old contract is wrong, or your task must change what it demands, stop and say so; a person decides, and a changed contract gets a new `version` that they freeze.

## A contract inside a Markdown document

When the contract is given to you inside a Markdown document, such as a scope document, pass the document itself: `verdict freeze --contract scope.md`, then `verdict run --contract scope.md`. The name must end in `.md`. The contract is the document's one fenced block that opens with the line ` ```toml verdict-contract ` (exactly that, at the start of the line) and ends at the next ` ``` ` line; it is an ordinary contract, with the same digest as the same text in a `.toml` file. A document with no such block, more than one, or one that is not closed is exit 3.

`freeze` and `run` then print one line on stderr, `verdict: contract source: scope.md sha256:<64 hex>`: the SHA-256 of the whole document. Report it with the verdict, so the document that was approved can be told from an edited one. Never copy the block into a `.toml` file, and never edit the document after it was approved.

When several documents apply, such as a scope document and its decision documents, pass `--contract` once per document, to `freeze` and then to `run`: `verdict run --contract scope.md --contract decision-a.md`. Each document is a contract of its own with its own verdict. `run` prints one `contract source:` line per document on stderr, in the order given, and one line per contract on stdout (`local/my-project/redact-logs v1 accept`), and exits 0 only when every contract accepts and 1 when any rejects. A document that cannot be read or has no single contract block, the same document twice, or two documents for the same project and thread is exit 3, and nothing is frozen or judged.

## Where records are kept

- By default, in a SQLite file in your user data folder. Nothing needs to run.
- `--store postgres://…` uses a Postgres database (tables in their own schema). `run` refuses a password in that URL: put a URL with one in `$OSS_VERDICT_STORE`. `--store memory` keeps nothing.
- `--server URL` uses a running `verdict-server`, sent the token in `$OSS_VERDICT_TOKEN` (there is no flag for it), with `--tenant` (or `$OSS_VERDICT_TENANT`) naming the token's organization. A token bound to environments runs only with one of them as `--env`. The server takes its store from `$DATABASE_URL` (for example `sqlite:///path/to/verdicts.db`), its credentials from `$OSS_VERDICT_CREDENTIALS` (or `OSS_VERDICT_AUTH=none` for no authentication), and listens on `$OSS_VERDICT_ADDR` (default `0.0.0.0:8080`, or `127.0.0.1:8080` without authentication).
- The server lists the verdicts that weighed a decision, newest first: `GET /v1/verdicts?tenant=local&decision_ref=D` (`local` is the default organization; `limit` up to 1000, and `before=<smallest id>` for the next page).
- The `verdict` command never reads `$DATABASE_URL`, which usually belongs to your application.

## Installing this skill

`verdict skill` prints the copy that matches the installed binary. Put it wherever your agent reads skills, for example:

```sh
mkdir -p .claude/skills/verdict && verdict skill > .claude/skills/verdict/SKILL.md
```

A trusted delivery controller may set `OSS_VERDICT_CHANGE` to JSON with `project`, `thread`, `repository` and `head` string fields to associate a newly recorded run with that exact change revision. An existing verdict does not create a new association when merely shown.

Use `verdict validate` to check a contract without freezing it or running checks. `init` detects the package manager from lockfiles and uses declared test and typecheck scripts; review them to ensure they actually run tests. Commit the contract and generated `.gitignore`; do not commit a local frozen-state store.

A check can declare `unavailable_exit = 42` (1–125) for missing evidence, and `measurement = true` to require a fresh bounded JSON measurement at `VERDICT_MEASUREMENT_PATH`. The check must enforce its own comparison. Only structured measurements are retained from its output, even on failure. See the CLI documentation for the schema.
