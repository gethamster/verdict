# Using oss-verdict with coding agents

The person decides what "done" means; the agent proves it. oss-verdict keeps the two apart: the obligations are frozen before the agent starts, and the verdict comes from checks the agent can't edit afterwards.

## The loop

| Step | Who | What |
|---|---|---|
| 1 | Agent | Writes obligations for the task in `.oss-verdict/contract.toml`: a claim, a falsifier and a check for each. |
| 2 | You | Review them. Add what's missing, cut what isn't the task. |
| 3 | You or the agent | `oss-verdict freeze`, before any code changes. |
| 4 | Agent | Does the work. |
| 5 | Agent | `oss-verdict run` before saying it is done. On a reject it fixes the work, never the contract. |
| 6 | Anyone | When a review, a bug report or a signal finds something the obligations missed, the agent adds the obligation that would have caught it, bumps `version` and freezes again. |

A verdict is final for its files in its environment: running again on unchanged files reprints it. The agent gets a new verdict by changing the files, not by retrying.

## The skill

The skill teaches an agent the loop above, how to write obligations that can fail, what each exit code means, and what to do when something was missed. `oss-verdict skill` prints the copy that matches the installed binary.

For Claude Code, install it as a project skill and commit it:

```sh
mkdir -p .claude/skills/oss-verdict && oss-verdict skill > .claude/skills/oss-verdict/SKILL.md
```

Other agents read the same file. Save it wherever the agent looks for instructions, or point the project's `AGENTS.md` at it. Reinstall it after upgrading oss-verdict. The source is [skills/oss-verdict/SKILL.md](../skills/oss-verdict/SKILL.md).

## A Stop hook

Claude Code runs Stop hooks whenever Claude finishes responding. This one keeps Claude working while the frozen contract rejects the current files, or can't decide yet. Save it as `.claude/hooks/verdict-stop.sh` and make it executable (`chmod +x`):

<!-- stop-hook -->
```sh
#!/bin/sh
# Claude Code Stop hook: keep Claude working while the frozen contract
# rejects these files or cannot decide yet.
input=$(cat)
case $input in
  *'"stop_hook_active":true'* | *'"stop_hook_active": true'*) exit 0 ;;  # blocked once already
esac
cd "${CLAUDE_PROJECT_DIR:-.}" || exit 0
[ -f .oss-verdict/contract.toml ] || exit 0    # no contract in this project
oss-verdict run --quiet >&2
case $? in
  1 | 2) exit 2 ;;   # reject or undecided: Claude reads the verdict and keeps working
esac
exit 0               # accept; an error or an unreachable store never blocks
```
<!-- /stop-hook -->

Then register it in `.claude/settings.json`:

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

- **Reject or undecided:** the hook exits 2, which stops Claude from finishing. Claude Code shows Claude the verdict, so it sees which obligation failed.
- **Accept:** Claude finishes normally.
- **It blocks once per stop.** When Claude tries to stop again, Claude Code marks the input with `stop_hook_active`, and the hook lets it stop. A reject on unchanged files would otherwise never clear, because the verdict is final for those files.
- **Errors never block.** A contract that isn't frozen yet, a check that could not run, or an unreachable store let Claude stop; run `oss-verdict run` yourself to see why.
- **It runs the checks after every change.** On unchanged files it only reprints the verdict. Set `timeout` (in seconds; the default is 600) above the time your checks take.
- `oss-verdict` must be on the `PATH` Claude Code runs hooks with.

Run `/hooks` in Claude Code to confirm it is registered. The [Claude Code hooks reference](https://code.claude.com/docs/en/hooks) has the details.

## Writing obligations with an agent

The skill covers this in full. The short version:

- **Write the falsifier first:** the observation that would prove the claim false. A check that can't fail proves nothing.
- **Use `expect`** for text only a real pass prints, so a command that exits 0 without doing its work still fails.
- **Cover the usual misses:** secrets in output, unusual inputs, retry-or-fix errors, the tool changing what it judges, two runs at once, platform differences and tests that can't fail. Write an obligation for each, or say in `limitations` why it doesn't apply.
- **Name what you find.** Kinds and origins can be your own, such as `kind = "security"` and `origin = "review_finding"`, so misses of the same kind can be found later. They never change a verdict.

[The contract file](cli.md#the-contract-file) lists every field.
