#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line holds "--redo" and "reason";
#  - docs/server.md: some line holds "verdict:redo";
#  - docs/cli.md, docs/server.md or docs/how-it-works.md: some line holds
#    "revision" and "newest" or "latest" (which verdict counts);
#  - docs/ci-and-gates.md: some line holds "image" and "--env" or
#    "OSS_VERDICT_ENV" (judge in an environment named for the sandbox or CI
#    image).
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md docs/server.md docs/how-it-works.md docs/ci-and-gates.md <<'PY'
import re, sys
cli, srv, how, gates = (open(p).read().splitlines() for p in sys.argv[1:5])
bad = []
def first(lines, pred):
    hit = [l for l in lines if pred(l)]
    return hit[0] if hit else None
def show(label, line):
    print(f"{label}: {(line[:300] + ('...' if len(line) > 300 else '')) if line else None!r}")
has = lambda l, p: re.search(p, l, re.I)
checks = [
    ("docs/cli.md, --redo", cli, lambda l: "--redo" in l and has(l, r"reason"),
     "docs/cli.md: no line describes --redo with its reason"),
    ("docs/server.md, verdict:redo", srv, lambda l: "verdict:redo" in l,
     "docs/server.md: no line names verdict:redo"),
    ("which revision counts", cli + srv + how, lambda l: has(l, r"revision") and has(l, r"newest|latest"),
     "docs: no line says the newest revision counts"),
    ("docs/ci-and-gates.md, the image", gates, lambda l: has(l, r"image") and ("--env" in l or "OSS_VERDICT_ENV" in l),
     "docs/ci-and-gates.md: no line says to name the environment for the image"),
]
for label, lines, pred, why in checks:
    line = first(lines, pred)
    show(label, line)
    if not line:
        bad.append(why)
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
