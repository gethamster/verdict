#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line holds "--brief";
#  - docs/cli.md: some line holds "output_tail";
#  - docs/cli.md: some line holds "limitations" and "list";
#  - docs/coding-agents.md or skills/oss-verdict/SKILL.md: some line holds
#    "--brief";
#  - docs/cli.md or docs/server.md: some line holds "output_tail" and
#    "secret" (a failed check's last lines are stored, so checks should not
#    print secrets).
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md docs/coding-agents.md skills/oss-verdict/SKILL.md docs/server.md <<'PY'
import re, sys
cli, agents, skill, server = (open(p).read().splitlines() for p in sys.argv[1:5])
has = lambda l, p: re.search(p, l, re.I)
checks = [
    ("--brief", cli, lambda l: "--brief" in l, "docs/cli.md: no line describes --brief"),
    ("output_tail", cli, lambda l: "output_tail" in l, "docs/cli.md: no line describes output_tail"),
    ("limitations list", cli, lambda l: has(l, r"limitations") and has(l, r"\blist\b"), "docs/cli.md: no line says limitations may be a list"),
    ("agents", agents + skill, lambda l: "--brief" in l, "neither docs/coding-agents.md nor the skill mentions --brief"),
    ("secrets", cli + server, lambda l: "output_tail" in l and has(l, r"secret"), "docs: no line says the stored tail may hold secrets a check prints"),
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
