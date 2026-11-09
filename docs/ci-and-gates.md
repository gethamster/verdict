# CI and merge gates

oss-verdict knows nothing about GitHub or any other git host. It gives an exit code and a verdict (Markdown, JSON or in-toto) for the exact files it judged, and any CI system or merge gate can act on those. Git is used only to tell which untracked files are ignored and, for `show --commit`, to check a commit out into a private temporary folder and read its contract, so this works the same with GitHub, Gitea, a self-hosted git server, a bare repository, or no git at all.

## Two setups

- **A shared service (a real gate).** An [`oss-verdict-server`](server.md) keeps contracts frozen before the work. CI and gates point at it with `--server` or `$OSS_VERDICT_SERVER`. If a change edits the contract file, or bumps `version` without anyone freezing the new version, `run` refuses with exit 3. So a change cannot write a new definition of "done". It could still point its contract file at a different frozen one, such as an older version, so a gate also checks that the contract file is the one on the protected branch (below).
- **No service (a report).** `oss-verdict run --store memory` freezes the contract from the checkout and runs it. Nothing is kept, and a change can edit its own contract, so treat the result as a report, not a gate.

## Any CI

```sh
out=$(mktemp)                            # outside the checkout
oss-verdict run --env ci-linux > "$out"   # with $OSS_VERDICT_SERVER set
code=$?
cat "$out"
exit $code
```

- **Write the verdict outside the checkout.** The shell creates the output file before oss-verdict starts, so a file inside the checkout becomes part of the files being judged.
- **Name the environment** with `--env`, so a gate can ask for that environment's verdict.
- **Run on a fresh clone.** The judged files are then exactly the commit as this machine checks it out, which is what `show --commit` takes of it. The verdict lists no limitations, unless the commit has submodules or CI checks out Git LFS pointers ([below](#a-merge-gate-on-any-git-server)).
- Act on the [exit code](cli.md#output-and-exit-codes): 0 accept, 1 reject, 2 run again, 3 fix the setup, 4 retry.

## GitHub Actions (non-blocking)

```yaml
name: verdict
on: [pull_request, push]
permissions:
  contents: read
jobs:
  verdict:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          # The PR's own commit, not GitHub's merge preview, so a gate can find its verdict.
          ref: ${{ github.event.pull_request.head.sha || github.sha }}
      - name: Install oss-verdict
        run: cargo install --locked --git https://github.com/gethamster/oss-verdict oss-verdict-cli
      - name: Verdict
        continue-on-error: true   # report the verdict, never block the merge
        env:
          OSS_VERDICT_SERVER: ${{ vars.OSS_VERDICT_SERVER }}
        run: |
          set +e
          oss-verdict run --env ci-linux > "$RUNNER_TEMP/verdict.md"
          code=$?
          cat "$RUNNER_TEMP/verdict.md" >> "$GITHUB_STEP_SUMMARY"
          exit $code
```

- The verdict appears in the run's summary. The job stays green whatever the verdict. Remove `continue-on-error` if a reject should show as a failed check.
- The runner must reach the service. A service on a private network needs a self-hosted runner on that network. Without one, use `--store memory` and treat the result as a report.
- Until there are prebuilt binaries, the install step builds from source. That needs read access to this repository while it is private.

## A merge gate on any git server

Wherever a commit is promoted (a required check, a merge queue, a server-side hook, or the job that pushes `main` to a self-hosted git server or a bare repository), read the verdict for that exact commit:

```sh
# BASE is the protected branch's current commit. The contract must be the one on
# that branch: a change to it is reviewed and frozen on its own (see below).
git -C REPO diff --quiet "$BASE" "$COMMIT" -- .oss-verdict/contract.toml || exit 3
oss-verdict show --commit "$COMMIT" --env ci-linux REPO    # with $OSS_VERDICT_SERVER set
# Promote only on exit 0.
```

- A change to the contract fails this check by design. Freeze the new version, then merge that change through review without this gate; the next commit is judged under it.
- For a project in a subdirectory, use its path (`sub/.oss-verdict/contract.toml`) and pass `--contract sub/.oss-verdict/contract.toml REPO`.
- `REPO` is a work tree or a bare repository, and is left as it is. `show --commit` checks the commit out into a private temporary folder (beside REPO's objects, else in the system's temporary folder) as `git clone` on this machine would, digests those files, and removes them. Its contract is read from the commit. This costs about what a checkout does, since the whole commit is written to disk: 2 to 4 seconds for 20,000 files, and as much disk space as their checkout (236 MB in one such repository).
- **Check out the same way as CI.** The gate writes the commit's files with this machine's global and system git config and the commit's own `.gitattributes`, never with REPO's own config, as a fresh clone does. So run it on the same OS family as CI, with the same `core.autocrlf`, `core.eol` and `core.symlinks`. A gate with `core.autocrlf=true` and a CI without it writes other bytes, so it finds no verdict, or the verdict of another commit whose files had those bytes.
- **Git LFS.** If CI checks out LFS pointers (as `actions/checkout` does without `lfs: true`), set `GIT_LFS_SKIP_SMUDGE=1` for the gate, so it writes the pointers too. If CI checks out the content, the gate needs git-lfs and REPO needs the objects (`git lfs fetch`).
- **Submodules.** `show --commit` writes each submodule as an empty folder, as a clone without `--recurse-submodules` does. A CI that checks submodules out (`submodules: true`) judges files the gate never has, so the gate never finds that verdict. Check out without them: every verdict then names the submodules as a limitation, since the checks did not see their files, and a change to only a submodule's commit keeps the digest.
- **Partial clones.** A clone made with `--filter` lacks most commits' files, and `show --commit` fetches nothing: it says so and exits 3. Fetch the commit (`git -C REPO fetch origin COMMIT`) or use a full clone.
- A commit whose paths are one file on this machine's file system (they differ only in case or Unicode normalization) is refused with exit 3: no checkout here holds all of its files. Run the gate on a file system that keeps them apart, as CI's does.
- `show` runs no checks. It reads the verdict that CI recorded for those files in that environment.
- Exit 2 means no accept or reject for that commit in that environment: CI has not run on it, its contract version was never frozen, or the verdict needs more evidence.

## What to trust

- Gate on the verdict CI computes on a fresh clone, not on one from a developer's or agent's checkout. A run judges the bytes on disk, but git decides which untracked files are ignored, and in a checkout the work was done in, whoever did the work could have told it to ignore more (the verdict names what was left out).
- `run` reuses any verdict already recorded for the same files and environment, so a gate is only as trustworthy as whoever can write to the store it reads. Agents must not be able to write to the gate's store: give them their own local store, and let only CI write to the shared one.
- The service has no authentication. Anyone who can reach it can freeze a contract, so keep it on a private network and keep freezing to the people or job you trust. [Coding agents](coding-agents.md) shows how to deny `freeze` to Claude Code.
- With `--store memory`, a change can edit its own contract. Only a shared service makes the check a gate.
- A job that runs the change's own workflow file can reach the service, so it could freeze a contract of its own. For a gate, freeze from a job the change cannot edit, and gate on the protected branch's contract as above.

## This repository's own checks

oss-verdict's own checks are [Dagger](https://dagger.io) functions in `.dagger/`. Each runs in a container with the toolchain `rust-toolchain.toml` pins, and the services the tests need (Postgres, ClickHouse, the OTel Collector) run as containers too, so a laptop and any CI run exactly the same checks. All a machine needs is the Dagger CLI, at the version in `dagger.json`, and a container runtime such as Docker.

```sh
dagger call check           # every check at once; exits non-zero if any fails
dagger call test-postgres   # or one check on its own
```

| Function | Runs |
|---|---|
| `fmt` | `cargo fmt --check` |
| `clippy` | `cargo clippy --all-targets -- -D warnings` |
| `test` | `cargo test --workspace` |
| `test-postgres` | the Postgres-backed tests (`-- --ignored`) against Postgres 17 |
| `test-clickhouse` | the round trip through the OTel Collector into ClickHouse, with `REQUIRE_CLICKHOUSE=1`. A skipped or ignored test fails it, and so does a run with no tests |
| `contract` | `scripts/verify-contract.sh` |
| `windows` | `cargo clippy` and `cargo build` of every target for `x86_64-pc-windows-gnu`, with mingw-w64. The tests are not run: there is no Windows to run them on |

- **From any CI:** give the job a container runtime, install the Dagger CLI and run `dagger call check`. Its exit code is the result.
- The cargo checks run one after another in one cache volume, which holds cargo's home, its target directory and a copy of the checkout, and they build without debug info or incremental data. A run after an edit rebuilds only what the edit changed, and a run on unchanged files is answered from Dagger's cache.
- A cold `dagger call check` leaves about 10 GB in Dagger's cache, images included. `scripts/engine-cache-budget.sh` checks it against a 15 GB budget.
- To cap the cache, put `{"gc": {"maxUsedSpace": "15GB"}}` in `engine.json` in Dagger's config folder (`~/.config/dagger/` on Linux, `~/Library/Application Support/dagger/` on macOS) before the CLI creates its engine container.
- To empty it, run `dagger core engine local-cache prune`.
- `.oss-verdict/contract.toml` has one obligation per check, each running its `dagger call`, so `oss-verdict run` judges this repository with exactly these checks. An optional obligation reports the cache budget.
