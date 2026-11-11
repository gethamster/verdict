#!/bin/sh
# The change is documented in docs/cli.md: some line (a paragraph is one line
# in the file) says checks start longest first (it holds "longest", any
# case); and some line says a run that ran out of memory with checks at once
# runs them again one at a time (it holds "one at a time" and "memory", any
# case, and "again" or "retr"). What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md <<'PY'
import re, sys
cli = open(sys.argv[1]).read().splitlines()
bad = []
def first(pred):
    hit = [l for l in cli if pred(l)]
    return hit[0] if hit else None
def show(label, line):
    print(f"{label}: {(line[:300] + ('...' if len(line) > 300 else '')) if line else None!r}")
lf = first(lambda l: re.search(r"longest", l, re.I))
show("docs/cli.md, longest first", lf)
if not lf:
    bad.append("docs/cli.md: no line says checks start longest first")
rt = first(lambda l: re.search(r"one at a time", l, re.I) and re.search(r"memory", l, re.I) and re.search(r"again|retr", l, re.I))
show("docs/cli.md, the retry", rt)
if not rt:
    bad.append("docs/cli.md: no line says a run out of memory runs the checks again one at a time")
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
