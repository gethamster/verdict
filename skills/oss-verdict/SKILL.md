---
name: oss-verdict
description: Prove work is done with oss-verdict. Use when starting a task that should be checked (write obligations and freeze them before the work), before saying a task is done (run the checks and read the verdict), when a verdict rejects, and when a review, a bug report or a signal finds something the obligations missed.
---

# oss-verdict

A **contract** lists **obligations**: claims about the work, each with a falsifier (what would prove it false) and a check (a shell command whose result is the evidence). You freeze the contract **before** the work and run it **after**. The verdict judges the exact files, in this environment:

- any mandatory obligation contradicted: **reject**;
- else any mandatory obligation unknown or inconclusive: **gather evidence**;
- else: **accept**.

States are never averaged, and optional obligations never block. These rules are fixed and versioned; everything else is yours to shape.

## The loop

1. `oss-verdict init` writes `.oss-verdict/contract.toml` with one check that runs the project's tests.
2. Write the obligations (below). Show them to the person you work for; they approve them.
3. `oss-verdict freeze`, before changing any code.
4. Do the work.
5. `oss-verdict run`, before saying the work is done. Read the exit code:
   - `0` accept: done.
   - `1` reject: fix the work and run again. Never change the contract to get an accept.
   - `2` undecided: more evidence or a person is needed (the output says which obligation), or, from `show`, these files have no verdict yet.
   - `3` error: a usage error, or a check that could not run (nothing was recorded; fix the cause and run again).
   - `4` unavailable: the store or service could not be reached; retry.
6. `oss-verdict show` prints the verdict again; `--format json` prints the stored record.

`oss-verdict demo` shows the whole loop on a sample project. `oss-verdict completions <shell>` prints shell completions, and `oss-verdict skill` prints this file.

## Writing obligations

```toml
[[check]]
id = "tests"
run = "cargo test"
expect = "test result: ok"      # text a pass must print, so zero tests run is not a pass

[[obligation]]
id = "no-secret-in-logs"
claim = "No secret is written to any log line."
falsifier = "a configured secret appears in captured log output"
check = "tests"
kind = "security"               # optional; see below
origin = "review_finding"       # optional; see below
decision_ref = "D-123"          # optional; the decision this enforces
# mandatory = true              # the default
```

- Write the falsifier first: the observation that would prove the claim false. A check must be able to fail.
- Run a tool as a command (`mytool`), not a script path (`sh mytool.sh`): every shell reports a missing command as 127, which oss-verdict treats as "could not run".
- Commit lock files and generated files. If the checks change the files being judged, the run stops.
- Cover the ways work usually goes wrong, and for each one either write an obligation or say in `limitations` why it does not apply:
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

A kind says what an obligation is about; an origin says where it came from. They organize coverage and make misses searchable, and they never change a verdict.

- Known kinds: `outcome` (the default), `preservation`, `integration`, `lifecycle`, `efficiency`, `provenance`, `authorization`, `reversibility`.
- Known origins: `explicit_user_requirement` (the default), `policy_default`, `provisional_interpretation`.
- When none fits, define your own: lowercase letters, digits and `_ - . : /`, starting with a letter, at most 64 characters. For example, kinds `security`, `data-loss`, `acme:perf`; origins `review_finding`, `bug_report`, `signal`, `boomerang`.
- Once you have named something, reuse the same name in later contracts, so the history stays searchable.

## When something was missed

When a review, a bug report, a signal from production or your own later work finds a problem that no obligation covered:

1. Write the obligation that would have caught it: a claim, a falsifier that describes the miss, and a check that fails on the current files.
2. Give it a kind for the category of the miss (your own if none fits) and an origin for where it was found, for example `review_finding`, `bug_report` or `signal`.
3. Add it to the contract, bump `version`, get it approved and `oss-verdict freeze`. Run once to see it reject, then fix the work and run until it accepts.
4. If the property must hold for all future work, keep it in the project's standing contract too.

## Changing a contract

A frozen contract never changes. To change any obligation or check, bump `version` in the file, get the change approved, and freeze again. Editing a contract to turn a reject into an accept defeats the point; say what failed instead.

## Where records are kept

- By default, in a SQLite file in your user data folder. Nothing needs to run.
- `--store postgres://…` uses a Postgres database (tables in their own schema); `--store memory` keeps nothing.
- `--server URL` uses a running `oss-verdict-server`, which can list the verdicts that weighed a decision: `GET /v1/verdicts?tenant=T&decision_ref=D`.
- oss-verdict never reads `$DATABASE_URL`.

## Installing this skill

`oss-verdict skill` prints the copy that matches the installed binary. Put it wherever your agent reads skills, for example:

```sh
mkdir -p .claude/skills/oss-verdict && oss-verdict skill > .claude/skills/oss-verdict/SKILL.md
```
