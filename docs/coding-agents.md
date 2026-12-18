# Using oss-verdict with coding agents

The person decides what "done" means; the agent proves it. The obligations are frozen before the agent starts, and a frozen version never changes: changing it means freezing a new version, and every verdict names the version it was judged against.

## The loop

| Step | Who | What |
|---|---|---|
| 1 | You, once per project | `oss-verdict init` writes `.verdict/contract.toml`. Install the skill and, for Claude Code, the Stop hook (below). |
| 2 | Coordinator | Writes obligations for the task: a claim, a falsifier and a check for each. |
| 3 | You | Review them. Add what's missing, cut what isn't the task. |
| 4 | You or the coordinator | `oss-verdict freeze --all`, before any code changes. |
| 5 | Coding agent | Does the work, then `oss-verdict run --all` before saying it is done. On a reject it fixes the work, never the contract. |
| 6 | Anyone | When a review, a bug report or a signal finds something the obligations missed, the coordinator proposes the requirement for the next version. |

A verdict stands for its files in its environment: running again on unchanged files reprints it. The agent gets a new verdict by changing the files, not by retrying. When a reject came from the machine and not the work (a flaky test, a missing tool), a person can [redo the verdict](cli.md#redoing-a-verdict) with `oss-verdict run --redo REASON`; the agent reports the problem instead of editing files only to be judged again.

To keep freezing contracts and marking accepted work `clean` in your hands, deny both to Claude in `.claude/settings.json`:

```json
{
  "permissions": {
    "deny": ["Bash(oss-verdict freeze *)", "Bash(oss-verdict outcome * clean*)"]
  }
}
```

This stops Claude's Bash tool from running `oss-verdict freeze` or recording a `clean` outcome, including inside a compound command; it can still record a `boomerang` on work it had to fix. A boomerang whose note contains " clean" is denied too, and a quoted `'clean'` is not matched. It is not a security boundary: the same command run from a script, through `sh -c` or by its full path is not matched ([Claude Code permissions](https://code.claude.com/docs/en/permissions)).

With a shared [service](server.md#authentication), the boundary is the agent's token, and withholding `contract:freeze` alone is not enough: a token that can run `oss-verdict run` can also post passing evidence for its own files and issue an accept. Give an agent `--store memory`, or a credential bound to an environment of its own (`"environments": ["agent"]`, run with `--env agent`), never one that may write evidence or verdicts for a gate's environment. A gate reads only its trusted caller's verdicts ([how a gate's verdicts are made](ci-and-gates.md#how-a-gates-verdicts-are-made)).

## The next task

Keep one standing contract per project. For a new task, add its obligations to `.verdict/contract.toml`, and keep the earlier ones that still hold so they catch regressions. Bump `version`, get the obligations approved, and freeze before changing code. `thread` names the line of versions; leave it as `init` wrote it.

Or give the task a contract of its own: a [change contract](cli.md#change-contracts) in `.verdict/changes/<name>/contract.toml`, with its scripts beside it. The standing contract then stays as it is, `oss-verdict freeze --all` freezes the new one with it, and `oss-verdict run --all` judges the work against every contract in the repository. A merged change contract is never edited or deleted, and a gate that runs with `--base` [refuses work that does either](ci-and-gates.md#a-gate-over-every-contract).

## The skill

The skill teaches an agent the loop above, how to write obligations that can fail, what each exit code means, and what to do when something was missed. `oss-verdict skill` prints the copy that matches the installed binary.

For Claude Code, install it as a project skill and commit it:

```sh
mkdir -p .claude/skills/oss-verdict && oss-verdict skill > .claude/skills/oss-verdict/SKILL.md
```

Reinstall it after upgrading oss-verdict. The source is [skills/oss-verdict/SKILL.md](../skills/oss-verdict/SKILL.md).

**Other agents** read the same file. Save it where the agent reads instructions, or add a line like this to the project's `AGENTS.md`:

```markdown
Before saying a task is done, run `oss-verdict run --all --brief` and follow `.claude/skills/oss-verdict/SKILL.md`.
```

The Stop hook below is specific to Claude Code; other agents rely on the skill alone.

In its own loop an agent should run `oss-verdict run --all --brief` (or set `OSS_VERDICT_BRIEF=1` for it). It then reads the progress and the last 50 lines of each check that failed or could not run, and none of what the passing checks printed ([brief output](cli.md#checks)).

## A Stop hook

Claude Code runs Stop hooks whenever Claude finishes responding. This hook checks the project and change contracts. It sends Claude back once, with the verdict, when a frozen contract rejects the current files or can't decide yet. Save it as `.claude/hooks/verdict-stop.sh` (`mkdir -p .claude/hooks` first), then make it executable with `chmod +x .claude/hooks/verdict-stop.sh`:

<!-- stop-hook -->
```sh
#!/bin/sh
# Claude Code Stop hook: when the frozen contract rejects these files or
# cannot decide yet, send Claude back once with the verdict.
input=$(cat)
if printf '%s' "$input" | grep -Eq '"stop_hook_active"[[:space:]]*:[[:space:]]*true'; then
  exit 0             # already sent back once for this stop
fi
cd "${CLAUDE_PROJECT_DIR:-.}" || exit 1
if [ ! -f .verdict/contract.toml ] && oss-verdict status --json | grep -q '"verdict": "no_contract"'; then
  exit 0
fi
oss-verdict run --all --brief >&2
case $? in
  0) exit 0 ;;       # accept
  1 | 2) exit 2 ;;   # reject or undecided: Claude reads the verdict and keeps working
  *) exit 1 ;;       # an error: shown to you as a hook notice; Claude may stop
esac
```
<!-- /stop-hook -->

Then merge this into `.claude/settings.json` (keep any settings already there), and commit the hook and the settings:

```json
{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/verdict-stop.sh",
            "timeout": 900
          }
        ]
      }
    ]
  }
}
```

How it behaves:

- **Reject or undecided:** the hook exits 2, so Claude doesn't finish yet. Claude Code shows Claude the verdict, so it sees which obligation failed.
- **Accept:** Claude finishes normally.
- **Once per stop.** When Claude tries to stop again, Claude Code marks the input with `stop_hook_active` and the hook lets it stop. A reject on unchanged files would otherwise never clear, because the verdict stands for those files. Claude's fix is not re-checked by the hook; the skill tells Claude to run `oss-verdict run` itself.
- **While the verdict rejects, every reply gets one continuation,** even a question to you. Right after a freeze, the first stop runs the new checks and usually rejects.
- **Errors never block.** A contract that isn't frozen yet, a check that could not run, an unreachable store or a missing `oss-verdict` on `PATH` show up as a hook notice with the reason, and Claude may stop.
- **It runs the checks after every change.** On unchanged files it only reprints the verdict. Set `timeout` (in seconds; the default is 600) above the time your checks take.

Run `/hooks` in Claude Code to confirm it is registered. The [Claude Code hooks reference](https://code.claude.com/docs/en/hooks) has the details.

## Traces from coding agents

oss-verdict reads agents' traces through OpenTelemetry's standard GenAI conventions, so any agent that exports OpenTelemetry fits the same pipeline. It has no code for a particular agent.

**Context comes from whoever launches the agent.** Set the same thread id on the agent's process and on `oss-verdict run`, in the environment you start the agent from (a Stop hook's `oss-verdict run` inherits it):

```sh
OTEL_RESOURCE_ATTRIBUTES=verdict.thread.id=<thread>,verdict.run.id=<run>
OSS_VERDICT_TRACE_THREAD=<thread>
```

- Use ids of letters, digits, `.`, `-` and `_`: `OTEL_RESOURCE_ATTRIBUTES` can't carry spaces, commas, quotes, semicolons or backslashes, and an SDK that can't parse it drops the whole variable.
- If `OTEL_RESOURCE_ATTRIBUTES` is already set, append to it (`…,verdict.thread.id=<thread>`) rather than replacing it.
- Checks inherit these variables too. A check that itself exports OpenTelemetry, such as an instrumented eval that calls a model, is then counted on the agent's thread; unset `OTEL_RESOURCE_ATTRIBUTES` in that check's `run` if it shouldn't be.
- Every span the agent exports then carries the thread and run as resource attributes, which oss-verdict reads like span attributes. The agent's own session id (for example `gen_ai.conversation.id`) stays on its spans, but the thread is now `<thread>`: look the work up with `oss-verdict traces <thread>`, not by the session id.
- A correction on the thread becomes a boomerang on the latest work accepted on that thread before the correction. This needs the run recorded to the service that reads the traces (`--server`, or that service's Postgres, with its URL in `$OSS_VERDICT_STORE` so that its password is not on a command line). When several deliveries share a thread, a correction attaches to the latest of them; give each delivery its own thread when corrections must land on the right one.

**Agents that don't follow the conventions are normalized in the OTel Collector,** with its `transform` processor, not in oss-verdict. The recipe below was checked against the versions it names; other agents need their own `transform` statements.

### Claude Code

Claude Code exports traces as a beta feature. Set these where it runs (your shell, the `env` block of `~/.claude/settings.json`, or managed settings; a repository's `.claude/settings*.json` can't set them), plus the launcher context above:

```sh
CLAUDE_CODE_ENABLE_TELEMETRY=1
CLAUDE_CODE_ENHANCED_TELEMETRY_BETA=1
OTEL_TRACES_EXPORTER=otlp
OTEL_EXPORTER_OTLP_PROTOCOL=http/json
OTEL_EXPORTER_OTLP_TRACES_ENDPOINT=http://localhost:4318/v1/traces
```

Its model-call spans (`claude_code.llm_request`) carry no `gen_ai.operation.name` and report tokens under plain names, and every span carries your account email. Add this processor to the Collector and to its traces pipeline (checked with Claude Code 2.1.318 and Collector contrib 0.164.0):

```yaml
processors:
  transform/claude-code:
    error_mode: ignore
    trace_statements:
      - context: span
        conditions:
          - name == "claude_code.llm_request"
        statements:
          - set(attributes["gen_ai.operation.name"], "chat")
          - set(attributes["gen_ai.usage.input_tokens"], attributes["input_tokens"]) where attributes["input_tokens"] != nil
          - set(attributes["gen_ai.usage.output_tokens"], attributes["output_tokens"]) where attributes["output_tokens"] != nil
          - set(attributes["gen_ai.usage.cache_read.input_tokens"], attributes["cache_read_tokens"]) where attributes["cache_read_tokens"] != nil
      # Optional: don't store the account email Claude Code puts on every span.
      - context: span
        conditions:
          - resource.attributes["service.name"] == "claude-code"
        statements:
          - delete_key(attributes, "user.email")

service:
  pipelines:
    traces:
      processors: [transform/claude-code, batch]
```

- Cost isn't on Claude Code's spans, so it shows as unknown.
- Claude Code sends no correction events; record a boomerang on its work with `oss-verdict outcome VERDICT boomerang`, or have whatever notices the problem send a `verdict.correction` event.
- Claude Code also puts your account ids on every span, and they are stored with the span unless you drop them the same way.

## Writing obligations with an agent

The skill covers this in full. The short version:

- **Write the falsifier first:** the observation that would prove the claim false. A check that can't fail proves nothing.
- **Give each obligation a check that tests exactly it,** not the whole suite. Use `expect` for text only a real pass prints, so a command that exits 0 without doing its work still fails.
- **Review changes to tests.** A frozen check is a command, and the tests it runs live in the project, so an agent can still change them. Read test changes along with the work.
- **Cover the usual misses:** secrets in output, unusual inputs, retry-or-fix errors, the tool changing what it judges, two runs at once, platform differences and tests that can't fail. Write an obligation for each, or say in `limitations` why it doesn't apply.
- **Name what you find.** Kinds and origins can be your own, such as `kind = "security"` and `origin = "review_finding"`, so misses of the same kind can be found later. They never change a verdict.

[The contract file](cli.md#the-contract-file) lists every field.
