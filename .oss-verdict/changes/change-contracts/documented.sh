#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line holds "files" and "frozen" or "freeze" (a check's
#    files are frozen with the contract);
#  - docs/cli.md: some line holds "--all" and ".oss-verdict/changes";
#  - docs/cli.md or docs/ci-and-gates.md: some line holds "--base";
#  - docs/how-it-works.md or docs/cli.md: some line holds "decision_ref" and
#    "UUID" (a decision's id may be a UUID).
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md docs/ci-and-gates.md docs/how-it-works.md <<'PY'
import re, sys
cli, gates, how = (open(p).read().splitlines() for p in sys.argv[1:4])
has = lambda l, p: re.search(p, l, re.I)
checks = [
    ("files frozen", cli, lambda l: has(l, r"\bfiles\b") and has(l, r"frozen|freeze"), "docs/cli.md: no line says a check's files are frozen with the contract"),
    ("--all", cli, lambda l: "--all" in l and ".oss-verdict/changes" in l, "docs/cli.md: no line describes --all and .oss-verdict/changes"),
    ("--base", cli + gates, lambda l: "--base" in l, "docs: no line describes --base"),
    ("decision_ref UUID", how + cli, lambda l: "decision_ref" in l and has(l, r"uuid"), "docs: no line says a decision_ref may be a UUID"),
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
