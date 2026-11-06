# CI and merge gates

oss-verdict knows nothing about GitHub or any other git host. It gives an exit code and a verdict (Markdown, JSON or in-toto) for the exact files it judged, and any CI system or merge gate can act on those. Git is used only to fingerprint the files and, for `show --commit`, to read the contract from a commit, so this works the same with GitHub, Gitea, a self-hosted git server, a bare repository, or no git at all.

## Two setups

- **A shared service (a real gate).** An [`oss-verdict-server`](server.md) with [credentials](server.md#authentication) keeps contracts frozen before the work. CI and gates point at it with `--server` or `$OSS_VERDICT_SERVER`, and send a token from `$OSS_VERDICT_TOKEN`. If a change edits the contract file, or bumps `version` without anyone freezing the new version, `run` refuses with exit 3. So a change cannot write a new definition of "done". It could still point its contract file at a different frozen one, such as an older version, so a gate also checks that the contract file is the one on the protected branch (below).
- **No service (a report).** `oss-verdict run --store memory` freezes the contract from the checkout and runs it. Nothing is kept, and a change can edit its own contract, so treat the result as a report, not a gate.

## Any CI

```sh
out=$(mktemp)                            # outside the checkout
oss-verdict run --env ci-linux > "$out"   # with $OSS_VERDICT_SERVER and $OSS_VERDICT_TOKEN set
code=$?
cat "$out"
exit $code
```

- **Write the verdict outside the checkout.** The shell creates the output file before oss-verdict starts, so a file inside the checkout becomes part of the files being judged.
- **Name the environment** with `--env`, so a gate can ask for that environment's verdict.
- **Run on a clean checkout.** The judged files are then exactly the commit's tree (`git rev-parse HEAD^{tree}`), and the verdict lists no limitations.
- Act on the [exit code](cli.md#output-and-exit-codes): 0 accept, 1 reject, 2 run again, 3 fix the setup (including a token the service refused), 4 retry.

## Where the token lives

A job that judges a change needs a token whose credential allows `read`, `attempt:write`, `evidence:write` and `verdict:issue` in its organization. Give it nothing more. A token with `contract:freeze` belongs to the people or the protected-branch job that freeze contracts, and must never be reachable from a job a change can edit: a change that can freeze can write its own definition of "done".

- Put the token in the CI system's secret store, and set `OSS_VERDICT_TOKEN` only on the step that runs `oss-verdict`. Never pass it on a command line, where other processes can read it.
- **A job that a change can edit can use its token as it likes**, including to post evidence for its own files. For a gate, the job that holds the token must run a workflow from the protected branch, which the change cannot edit.
- **Removing the token from the checks' environment is not a boundary.** oss-verdict takes `OSS_VERDICT_TOKEN` out of the environment of every check it runs, but on a shared runner a process can read its parent's environment. When the token and the checks share a job, run the checks in a container that does not get the token, so the change's code never runs beside it: write each check's `run` to start one (with [Dagger](https://dagger.io), say, or `docker run` without `-e OSS_VERDICT_TOKEN`). Only the `oss-verdict` process, which records the evidence and asks for the verdict, then holds the token.
- **Pull requests from forks get no secrets on GitHub**, so they have no token. They can only be judged report-only, with `--store memory`.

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
          OSS_VERDICT_TOKEN: ${{ secrets.OSS_VERDICT_TOKEN }}   # read, attempt:write, evidence:write, verdict:issue
        run: |
          set +e
          oss-verdict run --env ci-linux > "$RUNNER_TEMP/verdict.md"
          code=$?
          cat "$RUNNER_TEMP/verdict.md" >> "$GITHUB_STEP_SUMMARY"
          exit $code
```

- The verdict appears in the run's summary. The job stays green whatever the verdict. Remove `continue-on-error` if a reject should show as a failed check.
- The runner must reach the service. A service on a private network needs a self-hosted runner on that network. Without one, use `--store memory` and treat the result as a report.
- This job runs the change's own workflow file and checks beside the token, so it reports; it is not a gate ([where the token lives](#where-the-token-lives)). Pull requests from forks have no token and exit 3; give them `--store memory`.
- Until there are prebuilt binaries, the install step builds from source. That needs read access to this repository while it is private.

## A merge gate on any git server

Wherever a commit is promoted (a required check, a merge queue, a server-side hook, or the job that pushes `main` to a self-hosted git server or a bare repository), read the verdict for that exact commit:

```sh
# BASE is the protected branch's current commit. The contract must be the one on
# that branch: a change to it is reviewed and frozen on its own (see below).
git -C REPO diff --quiet "$BASE" "$COMMIT" -- .oss-verdict/contract.toml || exit 3
oss-verdict show --commit "$COMMIT" --env ci-linux REPO    # with $OSS_VERDICT_SERVER, and a read-only $OSS_VERDICT_TOKEN
# Promote only on exit 0.
```

- A change to the contract fails this check by design. Freeze the new version, then merge that change through review without this gate; the next commit is judged under it.
- For a project in a subdirectory, use its path (`sub/.oss-verdict/contract.toml`) and pass `--contract sub/.oss-verdict/contract.toml REPO`.
- `REPO` is a work tree or a bare repository. Nothing is checked out: the commit's files are fingerprinted from git, and its contract is read from the commit.
- `show` runs no checks. It reads the verdict that CI recorded for those files in that environment.
- Exit 2 means no accept or reject for that commit in that environment: CI has not run on it, its contract version was never frozen, or the verdict needs more evidence.

## What to trust

- With [credentials](server.md#authentication), only a token whose credential allows `contract:freeze` can freeze a contract, and every record names the caller whose token wrote it. Keep that token to the people or job you trust ([where the token lives](#where-the-token-lives)). [Coding agents](coding-agents.md) shows how to deny `freeze` to Claude Code.
- A service started with `OSS_VERDICT_AUTH=none` lets anyone who can reach it freeze a contract or write a verdict, so it is never a gate.
- With `--store memory`, a change can edit its own contract. Only a shared service makes the check a gate.
- A job that runs the change's own workflow file can use whatever token that workflow is given. For a gate, freeze from a job the change cannot edit, give the judging job no `contract:freeze`, and gate on the protected branch's contract as above.
