# The `oss-verdict` command

| Command | Does |
|---|---|
| `oss-verdict demo` | Runs the whole loop on a sample project in a temporary directory. Needs only a POSIX shell. |
| `oss-verdict init` | Writes `.oss-verdict/contract.toml` with a check that runs the project's tests. |
| `oss-verdict freeze` | Freezes the contract, before the work. |
| `oss-verdict run` | Runs the frozen checks on the current files and prints the verdict. |
| `oss-verdict show` | Prints the verdict for the current files again, or with `--commit REV` for a commit's files, read from git without a checkout ([merge gates](ci-and-gates.md#a-merge-gate-on-any-git-server)). With `--commit`, the contract is read from the commit too, and `--contract` names a path inside it, relative to DIR. |
| `oss-verdict outcome VERDICT boomerang\|clean` | Records what happened to accepted work afterwards ([outcomes](how-it-works.md#outcomes-and-the-boomerang-rate)). VERDICT is the number in the Verdict row of `run` or `show` (`1` for `#1`). Use the same `--store` or `--server` as the run. |
| `oss-verdict rate` | Shows the Boomerang Rate: how much accepted work came back. `--last N` (1 to 1000) and `--window-days D` (up to 3650) set what it counts. |
| `oss-verdict traces THREAD` | Shows what the [traces](how-it-works.md#traces) say about a thread: from a service that reads them (`--server`), or from the Postgres database such a service writes to (`--store postgres://…`). Exits 2 when the thread has none, 3 when the store keeps no traces, and 4 when the service is not reading traces right now (retry). |
| `oss-verdict completions <shell>` | Prints completions for bash, zsh, fish, PowerShell or elvish. |
| `oss-verdict skill` | Prints the [agent skill](coding-agents.md#the-skill) that matches this binary. |

`-h` shows the common options; `--help` also shows the advanced ones.

## The contract file

`.oss-verdict/contract.toml` lists checks (shell commands) and the obligations they prove:

```toml
project = "my-project"
thread = "main"                  # the line of versions; leave it as init wrote it
version = 1                      # bump, then freeze again, to change anything below

[[check]]
id = "tests"
run = "cargo test"
expect = "test result: ok"       # text a pass must print, matched as plain text
# timeout_secs = 600             # the default

[[obligation]]
id = "tests-pass"
claim = "The test suite passes."
falsifier = "any test fails"
check = "tests"                  # the id of a [[check]]; obligations may share one
# mandatory = true               # the default; optional obligations never block a verdict
```

- **At the top:** `author` (who wrote the obligations, default `unspecified`) and `decision_refs` are optional.
- **On an obligation**, all optional:
  - `decision_ref`: the decision it enforces; [verdicts can be looked up by it](how-it-works.md#verdicts-by-decision).
  - `kind` and `origin`: a known name or your own, such as `security` or `review_finding` ([the rules](how-it-works.md#contracts-and-obligations)).
  - `acceptance_rule`, `applicability`, `scope`, `limitations` and `required_coverage` ([field reference](verdict-predicate-v1.md#contract)).
- At least one obligation must be mandatory. Unknown fields are refused.
- Defaults never change, so the same file always freezes to the same contract.
- `init` picks the project's test command (`cargo test`, `go test ./...`, `pytest` or `npm test`). `cargo test` and `go test` pass when a project has no tests, so for Rust and Go it adds a second check, listing the tests without running them, that requires at least one test. For any other project it writes a check that fails until you set it.

## Freezing

`freeze` stores the contract and its digest. From then on it never changes: to change any check or obligation, bump `version` and freeze again. `run` never freezes, except with `--store memory` where nothing is kept, so the checks that judge the work are the ones frozen before it. A contract file edited without a version bump is refused.

## Checks

- A check runs as `sh -c <run>` in the project directory, in a session of its own. `sh` is the first one in a PATH directory that is absolute and outside the judged files, so the files being judged never supply it. The judged files are everything under the nearest folder above the project whose `.git` is a repository, as git finds it (an empty `.git` folder does not count, and the search stops at `GIT_CEILING_DIRECTORIES`), else the project directory.
- A directory counts as inside the judged files when its path as written or its real path (links resolved) is under them.
- The check's PATH keeps every absolute directory, in order, and drops relative ones, which would be read in the project. The verdict lists dropped entries as a limitation, and a check whose command is not found names them. So a check's other commands may come from PATH directories inside the files, such as an activated `.venv` or `node_modules/.bin`; the verdict then lists those directories as a limitation.
- What is trusted: the programs in PATH directories outside the files; your system and global git config (wherever `GIT_CONFIG_SYSTEM` and `GIT_CONFIG_GLOBAL` point) and command-line git config (`GIT_CONFIG_COUNT` with `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>`, or `git -c`); the in-project PATH directories the verdict lists; and the repository's own `.git` (see [the artifact](#the-artifact)).
- **Pass:** exit 0, with the `expect` text in its output when one is set. **Fail:** any other exit, including a crash.
- A pipeline's status is its last command's, so set `expect` when an earlier stage could fail unseen.
- **Could not run:** the command cannot start, is not found or not executable (126, 127), times out, or is stopped by SIGHUP, SIGINT, SIGKILL or SIGTERM (129, 130, 137, 143). The cause may be the files or the machine, so nothing about the files is recorded: fix it and run again. Any check stops the run this way, even one behind an optional obligation.
- Run scripts as commands (`./check.sh`), not through `sh` (`sh check.sh`). Every shell reports a missing command as 127; dash reports a missing script given to `sh` as 2, which is a fail.
- When a check's shell exits, its process group is killed. [On Windows](#on-windows) it is a job object.
- Checks must not write into the files they judge. After the checks, the files are read from disk again and compared with what was hashed before them, without asking git about them, since a check may have changed `.git`; git is asked only which new files it ignores. A file changed or deleted, or a new file git does not ignore, stops the run with exit 3, naming them: commit lock files and git-ignore build output. A file a check changes and puts back before it ends is not seen; that is out of scope.
- A check that reads git's own state (tags, `git describe`, a link into `.git`) depends on something the digest does not cover, so its result may differ in another clone of the same files.

## The artifact

The verdict judges the project's files, identified by a digest:

- **In a git work tree:** the whole work tree, as the tree git would write with every change staged. That is tracked files plus untracked files that are not ignored, including `.oss-verdict/contract.toml` itself. Your index is untouched, and on a clean checkout the tree is `HEAD^{tree}`. A project directory the repository ignores is refused.
- Every file is hashed afresh: the repository's index says which paths are tracked, not what they hold. Two things can still come from it: whether a file is executable or a link, where the repository's git does not read them from disk (`core.fileMode` or `core.symlinks` false, as on Windows, or as git's own probe sets them on a drive that cannot keep them; outside Windows the verdict names such a repository as a limitation); and the commit of a submodule that is not checked out.
- Then the files on disk are matched against that tree. Every file and link git does not ignore must be in it with the same kind, executable bit and content, which oss-verdict hashes itself, reading each file once; nothing in the tree may be missing from disk. Names match as git matches them: ignoring case where the file system does, and composed where git composes them (`core.precomposeUnicode`, on macOS).
- Where a file's bytes are not the blob git stored, they must be exactly what git's own checkout of that blob writes with the same attributes and settings (`git checkout-index`): line endings converted by `core.autocrlf`, `core.eol` or `eol=crlf`, a `working-tree-encoding`, an expanded `ident`. A file with `filter=lfs` must instead be the content of the Git LFS pointer git stored. Anything else is refused with exit 3, naming the files: a CRLF file whose commit holds CRLF under `text`, or one mixing CRLF and LF, needs `git add --renormalize` and a commit; a filter whose output git cannot turn back into these bytes cannot be judged, and must be removed wherever it is set.
- Files whose line endings follow this machine's git settings (`core.autocrlf`, `core.eol`) rather than their attributes are named as a limitation, since a checkout elsewhere may write others. With Git for Windows' default `core.autocrlf=true`, a CRLF checkout hashes as the LF files in its commit and is named; one whose attributes say `eol=crlf` is not.
- Git LFS files are hashed as their pointers, as git stores them. git-lfs must be on PATH outside the files to hash a file whose content is present, and so must it be for anyone recomputing the digest. Files present only as pointers (a clone made with `GIT_LFS_SKIP_SMUDGE=1`) are named as a limitation, since the checks saw the pointers, not the content.
- `git` is found like `sh` (it must be 2.31 or later) and runs with a PATH of only the directories outside the files. No hook runs (`core.hooksPath` points where none can exist), file-system monitors are off, and git fetches nothing (`protocol.allow=never`), so a partial clone is judged from what it has. The repository's own config (or its worktree's) may not define a filter driver (`filter.<name>.clean`, `.smudge` or `.process`) or a Git LFS extension (`lfs.extension.*`), which would run a program on the files, except the Git LFS filter that `git lfs install --local` writes. Unresolved merge conflicts are refused. Your system, global and command-line config are used.
- Nested repositories and submodules, at any depth, are judged the same way, and the tree records each at its checked-out commit. One with no commit checked out is refused, and so is one with changes not committed in it, naming the changed files. A submodule that is not checked out is recorded at the commit the index has for it, its folder must be empty, and the verdict names it as a limitation, since the checks did not see its files. A nested repository the judged one ignores is ignored like any other folder.
- Ignored files present before the checks (in the judged repository or one nested in it), empty folders, pipes, sockets and devices (git hashes none of them), and folders named `.git` that git does not read as a repository are named in the verdict's limitations, so a verdict from a clean CI checkout has none.
- **Outside git:** a manifest of every file's hash. Every `.git` is skipped, and those below the top are named as a limitation, as are pipes, sockets and devices. There are no ignore rules there, so keep build output out of the project directory.

A run in a work tree also trusts the repository's own `.git`: its config beyond the settings above, its refs and its index. Whoever can write there, such as an agent working in the checkout, may still find a way to make git see files other than the ones on disk. So the verdict to gate merges on is the one computed in CI on a fresh clone, where none of that was written by the work being judged: see [CI and merge gates](ci-and-gates.md).

[How to recompute either digest](verdict-predicate-v1.md#artifact-digest).

## Environments

A verdict is for one contract, one set of files and one environment. Once files have a verdict in this environment, `run` shows it and runs nothing, even after a flaky failure: change the files or bump `version` to be judged again. In another environment the same files are judged again and get their own verdict.

The environment is `--env`, else `$OSS_VERDICT_ENV`, else the OS and architecture (such as `macos-aarch64`). If two runs race and the verdict did not weigh this run's own evidence, the run exits 2 and says why.

When an agent does the work and its spans reach a service that [reads traces](how-it-works.md#traces), pass its trace thread with `--trace-thread ID` (or `$OSS_VERDICT_TRACE_THREAD`): its spans' `verdict.thread.id`, else their `gen_ai.conversation.id`. Record the run to that service (`--server`, or its Postgres with `--store`). A correction that agent's traces later mark as coming after acceptance then becomes a boomerang on this verdict. The thread is recorded only when the run records an attempt; a reprinted verdict keeps the thread of the run that made it.

## Where records are kept

| Store | How to choose it |
|---|---|
| One SQLite file, `verdicts.db`, in your user data folder | The default. `~/Library/Application Support/oss-verdict` on macOS; `$XDG_DATA_HOME/oss-verdict` or `~/.local/share/oss-verdict` on Linux; `%LOCALAPPDATA%\oss-verdict` on Windows |
| Another SQLite file | `--store sqlite://PATH` |
| A Postgres database | `--store postgres://…`. Tables live in the `oss_verdict` schema, so a project's existing database can host them |
| Nothing kept | `--store memory` |
| A running [`oss-verdict-server`](server.md) | `--server URL` |

- Nothing is written into the project, and a store inside the judged files is refused.
- `--store` defaults to `$OSS_VERDICT_STORE`, and `--server` to `$OSS_VERDICT_SERVER`. Setting both is an error.
- In `sqlite://~/…`, `~` is your home directory: `$HOME`, else `%USERPROFILE%` on Windows. Without either, it is refused.
- `--tenant` (or `$OSS_VERDICT_TENANT`, default `local`) names the organization.
- The command never reads `$DATABASE_URL`, which usually belongs to your application.
- Errors name what failed and how to fix it, never a password.

## Output and exit codes

`--format markdown` (the default) is for people, terminals and GitHub. `--format json` prints the stored record. `--format in-toto` prints an [in-toto Statement v1](verdict-predicate-v1.md) about the judged files, ready to be signed.

`run` and `show` exit with:

| Code | Means | What to do |
|---|---|---|
| 0 | accept | Done. |
| 1 | reject | Fix the work and run again. |
| 2 | undecided. From `run`: another run of these files issued the verdict first. From `show`: these files have no verdict yet | Run again to read the settled verdict, or `oss-verdict run` for a first one. |
| 3 | error, including invalid arguments; nothing was recorded | Fix the cause and run again. |
| 4 | the store or service is unavailable | Retry. |

A check from the CLI either passes or fails, and a check that could not run stops the run, so from `run` an obligation ends up supported or contradicted. Unknown and inconclusive states come from evidence posted through the [service's API](server.md).

## On Windows

Checks run in the `sh` of [Git for Windows](https://gitforwindows.org), so a contract means the same as on macOS and Linux. The differences:

- `sh` is the first `sh.exe` in a PATH directory outside the files, else `bin\sh.exe` of the Git for Windows install that a `git.exe` there belongs to (`git.exe` in its `cmd\` or `mingw64\bin\` (`clangarm64\bin\` on Arm), and the install has `usr\bin\sh.exe`). Without one, `run` stops with exit 3 and records nothing: install Git for Windows, or use WSL.
- `noglob` is removed from `$MSYS` for a check and everything it runs, since sh would otherwise read its command line without the quoting that keeps the run text whole.
- A check runs in a job object with a hidden console of its own, instead of a session. When its shell exits, the rest of the job is killed. Ctrl-C, Ctrl-Break or closing the console stops the checks and exits 3.
- A check's input is empty, and reading `/dev/tty` in sh ends at once, but a Windows program that reads keys from the console itself waits until the check's timeout.
- Stop a hung check with Ctrl-C in the console running oss-verdict, or let it time out. Ending a check's process from Task Manager or with `taskkill /F` makes it exit 1, which records a fail.
- A command that crashes in a way sh cannot report (a fast fail or a stack overflow, say) makes sh exit 127, so the check could not run rather than failed. So can a Windows program that exits with a negative code, such as `exit -1` in PowerShell.
- sh keeps only the low byte of a Windows program's exit code, so a code that is a multiple of 256 arrives as 0, a pass. Set `expect` on a check whose program could exit that way.
- Write Windows paths in `run` with `/` (`C:/tools/lint.exe`), since sh reads `\` as an escape.
- sh rewrites arguments that look like Unix paths (`/x`) when it starts a Windows program. Set `MSYS_NO_PATHCONV=1` in the check to pass them as written.
- Files have no executable bit. Outside git every file's mode in the manifest is `100644`, so a project with executable files gets a different digest than on macOS or Linux. Under git, modes come from the index.
- The default store is in `%LOCALAPPDATA%\oss-verdict`, and `~` in `sqlite://~/…` is `%USERPROFILE%` when `HOME` is unset.
