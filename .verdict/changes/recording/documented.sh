#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line says a run records in one request (it holds
#    "one request") and that its verdict weighs only that run's evidence
#    (it holds "only" and "evidence");
#  - docs/server.md: some line holds "one request" or "one transaction" and
#    names attempt:write, evidence:write and verdict:issue (what recording a
#    run in one request needs);
#  - docs/cli.md or docs/server.md: some line says to upgrade the service
#    (it holds "upgrade", and "service" or "server").
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md docs/server.md <<'PY'
import re, sys
cli = open(sys.argv[1]).read().splitlines()
srv = open(sys.argv[2]).read().splitlines()
bad = []
def first(lines, pred):
    hit = [l for l in lines if pred(l)]
    return hit[0] if hit else None
def show(label, line):
    print(f"{label}: {(line[:300] + ('...' if len(line) > 300 else '')) if line else None!r}")
has = lambda l, p: re.search(p, l, re.I)
one = first(cli, lambda l: has(l, r"one request") and has(l, r"\bonly\b") and has(l, r"evidence"))
show("docs/cli.md, one request", one)
if not one:
    bad.append("docs/cli.md: no line says a run records in one request and its verdict weighs only its own evidence")
ops = first(srv, lambda l: has(l, r"one (request|transaction)") and all(op in l for op in ("attempt:write", "evidence:write", "verdict:issue")))
show("docs/server.md, the request", ops)
if not ops:
    bad.append("docs/server.md: no line describes recording a run in one request with the operations it needs")
up = first(cli + srv, lambda l: has(l, r"upgrade") and has(l, r"service|server"))
show("upgrade", up)
if not up:
    bad.append("docs/cli.md, docs/server.md: no line says to upgrade the service")
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
