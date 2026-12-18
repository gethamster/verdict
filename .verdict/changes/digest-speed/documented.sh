#!/bin/sh
# The change is documented in docs/cli.md: some line (a paragraph is one
# line in the file) holds `--no-cache` and "cache"; and some line holds
# "cache" and `--server` (any case for "cache"), saying how a run with
# --server treats it. What the text says beyond that is for review.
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
nc = first(lambda l: "--no-cache" in l and re.search(r"cache", l.replace("--no-cache", ""), re.I))
show("docs/cli.md, --no-cache", nc)
if not nc:
    bad.append("docs/cli.md: no line describes the cache and --no-cache")
srv = first(lambda l: "--server" in l and re.search(r"cache", l.replace("--no-cache", ""), re.I))
show("docs/cli.md, the cache and --server", srv)
if not srv:
    bad.append("docs/cli.md: no line says how a --server run treats the cache")
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
