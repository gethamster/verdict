#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line holds "--tracked-list";
#  - docs/cli.md: some line holds "--tracked-list" and "index";
#  - docs/cli.md or docs/ci-and-gates.md: some line holds "--tracked-list"
#    and "git archive" or "ls-tree" (how to make the list).
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md docs/ci-and-gates.md <<'PY'
import re, sys
cli, gates = (open(p).read().splitlines() for p in sys.argv[1:3])
has = lambda l, p: re.search(p, l, re.I)
checks = [
    ("--tracked-list", cli, lambda l: "--tracked-list" in l, "docs/cli.md: no line describes --tracked-list"),
    ("index", cli, lambda l: "--tracked-list" in l and has(l, r"\bindex\b"), "docs/cli.md: no line says the list stands in for git's index"),
    ("how", cli + gates, lambda l: "--tracked-list" in l and has(l, r"git archive|ls-tree"), "docs: no line says how to make the list"),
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
