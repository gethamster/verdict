#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line holds "inputs" and "reuse" (a check's inputs,
#    and that an unchanged check's pass is reused);
#  - docs/cli.md: some line holds "--no-reuse";
#  - docs/cli.md: some line holds "--checks";
#  - docs/cli.md: some line holds "inputs" and says they are declared, not
#    observed or checked ("declared" or "promise" or "trust");
#  - docs/ci-and-gates.md: some line holds "--no-reuse" or "inputs" (what a
#    gate should do about reuse);
#  - skills/oss-verdict/SKILL.md: some line holds "inputs".
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md docs/ci-and-gates.md skills/oss-verdict/SKILL.md <<'PY'
import re, sys
cli, gates, skill = (open(p).read().splitlines() for p in sys.argv[1:4])
has = lambda l, p: re.search(p, l, re.I)
checks = [
    ("inputs reuse", cli, lambda l: has(l, r"\binputs\b") and has(l, r"reus"), "docs/cli.md: no line says an unchanged check's pass is reused"),
    ("--no-reuse", cli, lambda l: "--no-reuse" in l, "docs/cli.md: no line describes --no-reuse"),
    ("--checks", cli, lambda l: "--checks" in l, "docs/cli.md: no line describes show --checks"),
    ("on trust", cli, lambda l: has(l, r"\binputs\b") and has(l, r"declared|promise|trust"), "docs/cli.md: no line says inputs are declared, not observed"),
    ("gates", gates, lambda l: "--no-reuse" in l or has(l, r"\binputs\b"), "docs/ci-and-gates.md: no line says what a gate does about reuse"),
    ("skill", skill, lambda l: has(l, r"\binputs\b"), "skills/oss-verdict/SKILL.md: no line mentions inputs"),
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
