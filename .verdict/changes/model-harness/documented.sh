#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line holds "--model" and "--harness", and
#    "OSS_VERDICT_MODEL" and "OSS_VERDICT_HARNESS";
#  - docs/cli.md: some line names the fields the labels are recorded in,
#    "model_version" and "toolset_version";
#  - docs/cli.md: some line holds "label", "200" and "exit 3";
#  - docs/cli.md: some line holds "show" and "Attempt row";
#  - docs/cli.md: some line says a verdict keeps the labels of the run that
#    made it: it holds "keeps the labels" and "first run";
#  - docs/cli.md: some line holds "OSS_VERDICT_MODEL" and "check" (the
#    checks do not see it);
#  - skills/oss-verdict/SKILL.md: some line holds "--model" and "--harness".
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md skills/oss-verdict/SKILL.md <<'PY'
import re, sys
cli, skill = (open(p).read().splitlines() for p in sys.argv[1:3])
def all_of(*pats):
    return lambda l: all(re.search(p, l, re.I) for p in pats)
checks = [
    ("flags", cli, all_of("--model", "--harness", "OSS_VERDICT_MODEL", "OSS_VERDICT_HARNESS"), "docs/cli.md: no line describes --model and --harness with their variables"),
    ("fields", cli, all_of("model_version", "toolset_version"), "docs/cli.md: no line names the fields the labels are recorded in"),
    ("limits", cli, all_of("label", "200", "exit 3"), "docs/cli.md: no line says what a label may be"),
    ("show", cli, all_of(r"\bshow\b", "Attempt row"), "docs/cli.md: no line says what show prints"),
    ("first", cli, all_of("keeps the labels", "first run"), "docs/cli.md: no line says a verdict keeps the first run's labels"),
    ("checks", cli, all_of("OSS_VERDICT_MODEL", "check"), "docs/cli.md: no line says the checks do not see the labels"),
    ("skill", skill, all_of("--model", "--harness"), "skills/oss-verdict/SKILL.md: no line describes --model and --harness"),
]
bad = []
for label, lines, pred, why in checks:
    hit = [l for l in lines if pred(l)]
    print(f"{label}: {(hit[0][:200] if hit else None)!r}")
    if not hit:
        bad.append(why)
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
