# CI and merge gates

verdict knows nothing about GitHub or any other git host. It gives an exit code and a verdict (Markdown, JSON or in-toto) for the exact files it judged, and any CI system or merge gate can act on those. Git is used only to tell which untracked files are ignored and, for `show --commit`, to check a commit out into a private temporary folder and read its contract, so this works the same with GitHub, Gitea, a self-hosted git server, a bare repository, or no git at all.

## Upgrade note for CI runners

Earlier versions could return an existing decision even with `--no-reuse`. Now `--no-reuse` repeats the checks on identical files. If a decision exists for this contract and environment, the new result becomes a revision. The original evidence stays available.

Before you upgrade, check release jobs that retry the same commit. With `--no-reuse`, a service account without `verdict:redo` gets exit code 3 on that retry. Remove the flag from automatic retries if the recorded result is sufficient. If you need new evidence, use a separate reviewer-controlled job with that permission. Keep it off the implementation agent.

## Two setups

- **A shared service (a real gate).** An [`verdict-server`](server.md) with [credentials](server.md#authentication) keeps contracts frozen before the work, and one trusted caller issues the verdicts the gate reads ([below](#how-a-gates-verdicts-are-made)). CI and gates point at it with `--server` or `$OSS_VERDICT_SERVER`, send a token from `$OSS_VERDICT_TOKEN`, and name the token's organization with `--tenant` or `$OSS_VERDICT_TENANT`. If a change edits the contract file, or bumps `version` without anyone freezing the new version, `run` refuses with exit 3. So a change cannot write a new definition of "done". It could still point its contract file at a different frozen one, such as an older version, so a gate also checks that the contract file is the one on the protected branch ([below](#a-merge-gate-on-any-git-server)).
- **No service (a report).** `verdict run --store memory` freezes the contract from the checkout and runs it. Nothing is kept, and a change can edit its own contract, so treat the result as a report, not a gate.

## How a gate's verdicts are made

A verdict stands for its contract, files and environment: the one issued is the one every later run and every gate reads, until someone allowed to [redoes it](#redoing-a-gates-verdict). So a gate must know who issued it.

1. **One trusted caller, bound to the gate's environment.** Give the gate's runner a credential such as `{"caller_id": "ci-gate", "tenant_id": "acme", "token_sha256": "…", "allowed_operations": ["read", "attempt:write", "evidence:write", "verdict:issue"], "environments": ["ci-gate"]}`, and give no other credential `evidence:write` or `verdict:issue` for `ci-gate`. A credential without `environments` writes for every environment, the gate's included, so bind every other writing credential to environments of its own.
2. **A job the change cannot edit.** The runner's job comes from the protected branch (on GitHub, a workflow read from the base branch) or from a runner the platform operates outside the repository. A job defined in the change's own workflow file can use its token as it likes.
3. **Checks in containers without the token.** The change's code runs only inside containers that do not get the token, so only the `verdict` process, which records the evidence and the verdict, holds it ([where the token lives](#where-the-token-lives)).
4. **The gate reads only that caller's verdicts.** It always passes `--issued-by ci-gate` (or `$OSS_VERDICT_ISSUED_BY`) to `show`, which then exits 2 with "no verdict issued by ci-gate for these files" for a verdict anyone else issued.
5. **Everyone else reports.** Pull request jobs, pull requests from forks and coding agents use `--store memory`, or a credential bound to a different environment (such as `"environments": ["pr"]`). Never give them `evidence:write` or `verdict:issue` for the gate's environment.

Withholding `contract:freeze` alone is not enough. A token that can run `verdict run` can also post passing evidence for failing files through the API and issue a verdict, and that verdict would then be the one the honest run reprints. What makes the gate honest is that only the trusted caller can write for its environment, and that the gate reads only that caller's verdicts.

### Reuse at a gate

A check that declares [`inputs`](cli.md#inputs-and-reuse) is not run again while the files they name are unchanged: the run records the check's earlier pass again for the new files. That makes a gate's verdict cheaper, and it changes what the verdict rests on, so decide it per gate:

- Reuse is recorded on the verdict. A limitation names each check that was not run, and each reused piece of evidence has `reused_from`, the id of the evidence of the run that ran the check. `verdict show --format json` prints the limitations.
- A gate's run reuses only what the gate recorded: a pass in the gate's environment, for the same contract version, recorded with the gate's own credential. A pass that a pull request job, an agent or any other caller recorded is never reused, and neither is a fail.
- Inputs are declared by the contract's author and not observed. A check that reads a file outside its inputs keeps its pass when that file changes. Review a contract's `inputs` when it is approved and frozen, as you review its checks.
- Use `--no-reuse` to run all selected checks. A first decision needs normal write permission. A new revision on identical files requires `verdict:redo`. Reserve that operation for a trusted reviewer or a job the reviewer starts.

### Name the environment for the image

A verdict says what the checks found in one environment, so the environment's name should change when the machine does. Name a gate's environment for the sandbox or CI image its checks run in: pass `--env`, or set `OSS_VERDICT_ENV`, to a name that holds the image's digest or version, such as `ci-gate-sha256-4f9c…` or `ci-gate-2026-11`, and give `show` the same name.

- A new image is then a new environment: the same files are judged again there, with no one redoing anything, and the verdicts of the old image stay as they were. No check's pass is reused from the old image either.
- A name such as `ci-gate` that outlives its image hides the change: files rejected because the old image lacked a tool keep that reject until they change or someone redoes it.
- A credential bound to `environments` writes only for the names listed, so add the new name to the gate's credential when the image changes. That is a step for whoever operates the gate, like the image change itself.

### Redoing a gate's verdict

When a gate's reject came from the machine (a flaky test, a tool the image lacked, a network that was down), the files have done nothing wrong, and editing them only to be judged again leaves junk in the history. `verdict run --redo REASON` judges the same files again in the same environment and records a new revision of the verdict with the reason; the gate then reads that newest revision ([how](cli.md#redoing-a-verdict)).

- Redoing needs the operation `verdict:redo`. It belongs to the people or the service operating the gate: a maintainer's credential, or a job only they can start. Bind it to the gate's environment like any writing credential.
- Never give `verdict:redo` to the agents or jobs whose work is judged. A caller that can redo its own reject can run a flaky check until it passes, and the gate would read that accept.
- Keep `verdict:redo` off the everyday runner. A repeated `--no-reuse` request can require the same permission as `--redo`.
- A gate that passes `--issued-by ci-gate` reads only revisions `ci-gate` issued. A redo made with another caller's token is a verdict that caller issued, so the gate reports none (exit 2) until the redo is made as the trusted caller, for example by a manually started job that holds a `ci-gate` credential with `verdict:redo`.
- Every revision stays on the record with who issued it and why it was redone, so a reject that was redone into an accept can be reviewed later.

## Where the token lives

- Put each token in the CI system's secret store, and set `OSS_VERDICT_TOKEN` only on the step that runs `verdict`. Never pass it on a command line or in the `--server` URL, where other processes and logs can read it; the CLI refuses a URL with a user or password.
- **Removing the token from the checks' environment is not a boundary.** verdict takes every `OSS_VERDICT_*` variable, the token among them, out of the environment of every check it runs, but on a shared runner a process can read its parent's environment. When the token and the checks share a job, write each check's `run` to start a container that does not get the token (with [Dagger](https://dagger.io), say, or `docker run --rm -v "$PWD":/src -w /src IMAGE COMMAND`, without `-e OSS_VERDICT_TOKEN`), so the change's code never runs beside it. A check that runs a script from the checkout on the runner itself hands the change the token.
- The container sees the checkout, so check out without leaving credentials in `.git/config` (`persist-credentials: false` on GitHub).
- **Pull requests from forks get no secrets on GitHub**, so they have no token. They can only be judged report-only, with `--store memory`.

## Any CI

```sh
out=$(mktemp)                            # outside the checkout
verdict run --env ci-gate > "$out"   # with $OSS_VERDICT_SERVER, $OSS_VERDICT_TENANT and $OSS_VERDICT_TOKEN set
code=$?
cat "$out"
exit $code
```

- **Write the verdict outside the checkout.** The shell creates the output file before verdict starts, so a file inside the checkout becomes part of the files being judged.
- **Name the environment** with `--env`, so a gate can ask for that environment's verdict, and [name it for the image](#name-the-environment-for-the-image) the checks run in.
- **Run on a fresh clone.** The judged files are then exactly the commit as this machine checks it out, which is what `show --commit` takes of it. The verdict lists no limitations, unless the commit has submodules or CI checks out Git LFS pointers ([below](#a-merge-gate-on-any-git-server)).
- **A tree without `.git`.** A runner that gets the commit as an archive (`git archive`, a tarball) and runs `git init` there so build output is ignored has no git index, so git calls the commit's own files ignored wherever its ignore rules match them, and the tree gets another digest than `show --commit` computes. Pass `--tracked-list FILE`, the output of `git -c core.quotePath=false ls-tree -r --name-only COMMIT`, to that `run`: the listed files are then judged as tracked files are, and the gate finds the verdict ([trees without a git index](cli.md#trees-without-a-git-index)). Make the list where the commit is, outside what the change can write.
- `run` first asks the service who the token belongs to, and exits 3 with nothing recorded when its credential lacks an operation `run` needs, is for another organization, or is bound to other environments.
- Act on the [exit code](cli.md#output-and-exit-codes): 0 accept, 1 reject, 2 run again, 3 fix the setup (including a token the service refused), 4 retry.

## A gate over every contract

A repository can keep a contract for each change beside its standing one ([change contracts](cli.md#change-contracts)). One command then judges a change against all of them, and against the branch it is going to:

```sh
git fetch origin main                                            # the target branch, so its commit is in the clone
verdict run --all --base origin/main --env ci-gate           # exit 0 only when every contract accepts
```

- A gate runs `verdict run --all --base <the target branch>`. `--all` judges the standing contract and every change contract, each with its own verdict, and exits 0 only when every one accepts ([the lines and the exit codes](cli.md#change-contracts)).
- `--base` makes the target branch's contracts count. Every contract file that revision holds must be in the checkout byte for byte, or with a higher `version`, and a higher version must be frozen like any contract. Work that deletes a contract, or edits one without a higher version, is refused with exit 3 before any check runs. Contracts the work adds are judged as usual.
- The clone must hold the base revision: fetch the target branch first (with `actions/checkout`, `fetch-depth: 0` or a fetch of that branch). A revision git cannot resolve is exit 3.
- **Separate contract author and implementer.** The author supplies the checks. A trusted reviewer approves the version before implementation. Keep `contract:freeze` off the implementer’s credential. A version increase alone does not prove approval. On a persistent store, `run` requires a frozen version and checks the exact bytes of scripts listed in `files`.
- **That guarantee needs the shared service.** On a local store (the default SQLite file, or any `--store`) there are no credentials: anyone who can run `verdict freeze` can freeze, the agent included. There, `--all` and `--base` still catch a deleted contract or an unfrozen edit, but freezing is not a person's approval. Only an [`verdict-server`](server.md) with credentials can withhold `contract:freeze`.
- The job that names the base must be one the change cannot edit, like the rest of the gate ([above](#how-a-gates-verdicts-are-made)): work that could change `--base` could point it at its own commit.
- Where a commit is promoted, `verdict show --all --commit "$COMMIT" --env ci-gate --issued-by ci-gate REPO` reads the verdicts of every contract in that commit and exits 0 only when the trusted caller accepted each one ([a merge gate on any git server](#a-merge-gate-on-any-git-server)).

## GitHub Actions

Install the CLI from the public repository.

```sh
cargo install --locked --git https://github.com/gethamster/verdict verdict --bin verdict
```

For a local trial before release, run `cargo install --locked --path crates/verdict --bin verdict` from a trusted checkout of Verdict. Keep the CLI installation separate from the pull request under review.

### A report on every pull request

```yaml
name: verdict-report
on: [pull_request]
permissions:
  contents: read
jobs:
  report:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          ref: ${{ github.event.pull_request.head.sha }}
          persist-credentials: false
      - name: Install verdict
        run: cargo install --locked --git https://github.com/gethamster/verdict verdict --bin verdict
      - name: Verdict (report)
        continue-on-error: true   # report the verdict, never block the merge
        run: |
          set +e
          verdict run --store memory --env pr > "$RUNNER_TEMP/verdict.md"
          code=$?
          cat "$RUNNER_TEMP/verdict.md" >> "$GITHUB_STEP_SUMMARY"
          exit $code
```

- It runs the change's own workflow file and code, forks included, so it holds no token and keeps nothing.
- The verdict appears in the run's summary. Remove `continue-on-error` if a reject should show as a failed check.

### The gate's runner

```yaml
name: verdict-gate
on: pull_request_target   # this file is read from the base branch, so a change cannot edit it
permissions:
  contents: read
jobs:
  gate:
    # Pull requests from forks get the report, not the gate.
    if: github.event.pull_request.head.repo.full_name == github.repository
    runs-on: ubuntu-latest
    environment: verdict-gate   # holds the gate's token; let only the protected branch use it
    steps:
      - uses: actions/checkout@v4
        with:
          # The PR's own commit, not GitHub's merge preview, so the gate can find its verdict.
          ref: ${{ github.event.pull_request.head.sha }}
          persist-credentials: false
      - name: Install verdict
        run: cargo install --locked --git https://github.com/gethamster/verdict verdict --bin verdict
      - name: Verdict
        env:
          OSS_VERDICT_SERVER: ${{ vars.OSS_VERDICT_SERVER }}
          OSS_VERDICT_TENANT: acme
          OSS_VERDICT_TOKEN: ${{ secrets.OSS_VERDICT_GATE_TOKEN }}   # ci-gate, bound to the ci-gate environment
        run: verdict run --env ci-gate > "$RUNNER_TEMP/verdict.md"
```

- This job has your secrets and checks out the change's code, so every check in the frozen contract must run that code in a container without the token ([where the token lives](#where-the-token-lives)).
- verdict is installed from its own repository, never from the checkout.
- Keep the gate's token in an environment whose deployment branches are only the protected branch, so a workflow the change adds cannot name it.
- The runner must reach the service. A service on a private network needs a self-hosted runner on that network.
- Until there are prebuilt binaries, the install step builds from source. That needs read access to this repository while it is private.

## A merge gate on any git server

Wherever a commit is promoted (a required check, a merge queue, a server-side hook, or the job that pushes `main` to a self-hosted git server or a bare repository), read the trusted caller's verdict for that exact commit:

```sh
# BASE is the protected branch's current commit. The contract must be the one on
# that branch: a change to it is reviewed and frozen on its own (see below).
git -C REPO diff --quiet "$BASE" "$COMMIT" -- .verdict/contract.toml || exit 3
verdict show --commit "$COMMIT" --env ci-gate --issued-by ci-gate REPO
# With $OSS_VERDICT_SERVER, $OSS_VERDICT_TENANT and a read-only $OSS_VERDICT_TOKEN. Promote only on exit 0.
```

- `--issued-by ci-gate` makes a verdict that anyone but `ci-gate` issued count as none (exit 2).
- A change to the contract fails this check by design. Freeze the new version, then merge that change through review without this gate; the next commit is judged under it.
- For a project in a subdirectory, use its path (`sub/.verdict/contract.toml`) and pass `--contract sub/.verdict/contract.toml REPO`.
- `REPO` is a work tree or a bare repository, and is left as it is. `show --commit` checks the commit out into a private temporary folder (beside REPO's objects, else in the system's temporary folder) as `git clone` on this machine would, digests those files, and removes them. Its contract is read from the commit. This costs about what a checkout does, since the whole commit is written to disk: 2 to 4 seconds for 20,000 files, and as much disk space as their checkout (236 MB in one such repository).
- **Check out the same way as CI.** The gate writes the commit's files with this machine's global and system git config and the commit's own `.gitattributes`, never with REPO's own config, as a fresh clone does. So run it on the same OS family as CI, with the same `core.autocrlf`, `core.eol` and `core.symlinks`. A gate with `core.autocrlf=true` and a CI without it writes other bytes, so it finds no verdict, or the verdict of another commit whose files had those bytes.
- **Git LFS.** If CI checks out LFS pointers (as `actions/checkout` does without `lfs: true`), set `GIT_LFS_SKIP_SMUDGE=1` for the gate, so it writes the pointers too. If CI checks out the content, the gate needs git-lfs and REPO needs the objects (`git lfs fetch`).
- **Submodules.** `show --commit` writes each submodule as an empty folder, as a clone without `--recurse-submodules` does. A CI that checks submodules out (`submodules: true`) judges files the gate never has, so the gate never finds that verdict. Check out without them: every verdict then names the submodules as a limitation, since the checks did not see their files, and a change to only a submodule's commit keeps the digest.
- **Partial clones.** A clone made with `--filter` lacks most commits' files, and `show --commit` fetches nothing: it says so and exits 3. Fetch the commit (`git -C REPO fetch origin COMMIT`) or use a full clone.
- A commit whose paths are one file on this machine's file system (they differ only in case or Unicode normalization) is refused with exit 3: no checkout here holds all of its files. Run the gate on a file system that keeps them apart, as CI's does.
- `show` runs no checks. It reads the verdict that the gate's runner recorded for those files in that environment.
- Exit 2 means no accept or reject from `ci-gate` for that commit in that environment: the runner has not run on it, its contract version was never frozen, the verdict needs more evidence, or someone else issued it.

## What to trust

- Gate on the verdict the gate's runner computes on a fresh clone, not on one from a developer's or agent's checkout. A run judges the bytes on disk, but git decides which untracked files are ignored, and in a checkout the work was done in, whoever did the work could have told it to ignore more (the verdict names what was left out).
- With [credentials](server.md#authentication), every record names the caller whose token wrote it, and a credential writes only in its organization and, with `environments`, only for its environments. Keep `contract:freeze` to the people or job you trust; [Coding agents](coding-agents.md) shows how to deny `freeze` to Claude Code.
- A gate trusts one caller bound to its environment, whose job a change cannot edit, and reads only its verdicts ([above](#how-a-gates-verdicts-are-made)). Withholding `contract:freeze` from everyone else is not enough.
- A service started with `OSS_VERDICT_AUTH=none` lets anyone who can reach it freeze a contract or write a verdict, so it is never a gate. Records it wrote, like any written before credentials were turned on, carry unverified principals.
- A direct Postgres store (`--store postgres://…`, or the same URL in `$OSS_VERDICT_STORE`) is never a gate: the writer holds the database's credentials, so it can write any contract, evidence or verdict there, with no caller, operation or environment checked. Keep the database's URL with the service, and give jobs a token.
- With `--store memory`, a change can edit its own contract. Only a shared service makes the check a gate.
- For a gate, freeze from people or a job the change cannot edit, and gate on the protected branch's contract as above.

## This repository's own checks

verdict's own checks are [Dagger](https://dagger.io) functions in `.dagger/`. Each runs in a container with the toolchain `rust-toolchain.toml` pins, and the services the tests need (Postgres, ClickHouse, the OTel Collector) run as containers too, so a laptop and any CI run exactly the same checks. All a machine needs is the Dagger CLI, at the version in `dagger.json`, and a container runtime such as Docker.

```sh
dagger call check           # every check at once; exits non-zero if any fails
dagger call test-postgres   # or one check on its own
```

| Function | Runs |
|---|---|
| `fmt` | `cargo fmt --check` |
| `clippy` | `cargo clippy --all-targets -- -D warnings` |
| `test` | the contribution guide and PR template check, then the workspace tests, with `cargo nextest run --workspace`, then the doc tests with `cargo test --doc` |
| `test-postgres` | the Postgres-backed tests (the ignored ones, with `cargo nextest run --run-ignored only`) against Postgres 17 |
| `test-clickhouse` | the round trip through the OTel Collector into ClickHouse, with `REQUIRE_CLICKHOUSE=1`. A skipped or ignored test fails it, and so does a run with no tests |
| `contract` | `scripts/verify-contract.sh` |
| `contracts` | Freeze all repository contracts and their listed files in a temporary SQLite database. This does not run the commands or authorize the changes. |
| `windows` | `cargo clippy` of every target for `x86_64-pc-windows-gnu`, with mingw-w64. It links nothing, so a link error shows up only in `dagger call build --platform windows/amd64`. The tests are not run: there is no Windows to run them on |

- **From any CI:** give the job a container runtime, install the Dagger CLI and run `dagger call check`. Its exit code is the result.
- The checks get only the files they read: the Cargo manifests, `rust-toolchain.toml`, `crates/`, `contract/`, `.verdict/`, `CONTRIBUTING.md`, `.github/pull_request_template.md`, `fixtures/`, `skills/`, the documents the tests check (`README.md`, `docs/coding-agents.md`, `docs/verdict-predicate-v1.md`), `scripts/verify-contract.sh` and the Collector's config. An edit to any other file, such as the rest of the docs, is answered from Dagger's cache. A test that reads a file outside that list fails until the list in `.dagger/` names it.
- The cargo checks run one after another in one cache volume, which holds cargo's home, its target directory and a copy of the checkout. They build without debug info or incremental data, and the Linux ones link with the `lld` that ships with the toolchain. A run after an edit rebuilds only what the edit changed.
- A cold `dagger call check` leaves about 9.3 GB in Dagger's cache, images included. `scripts/engine-cache-budget.sh` checks it against a 15 GB budget.
- To cap the cache, put `{"gc": {"maxUsedSpace": "15GB"}}` in `engine.json` in Dagger's config folder (`~/.config/dagger/` on Linux, `~/Library/Application Support/dagger/` on macOS) before the CLI creates its engine container.
- To empty it, run `dagger core engine local-cache prune`.
- `.verdict/contract.toml` has one obligation per check, each running its `dagger call`, so `verdict run` judges this repository with exactly these checks. It says `parallel = true`, so they run at the same time. An optional obligation reports the cache budget.
