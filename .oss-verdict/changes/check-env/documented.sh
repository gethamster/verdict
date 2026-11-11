#!/bin/sh
# The changes are documented:
#  - docs/cli.md: some line (a paragraph is one line in the file) says what
#    checks do not get, naming the whole prefix: it holds `OSS_VERDICT_*` or
#    `OSS_VERDICT_` followed by a backtick, and "check" (any case);
#  - docs/cli.md: some line holds `--store` and "password" (any case);
#  - docs/cli.md: some line holds "limitation" (any case) and "at a time",
#    "at once" or "--jobs";
#  - docs/ci-and-gates.md: some line holds "postgres" (any case), `--store`,
#    "gate" (any case) and "never" or "not".
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md docs/ci-and-gates.md <<'PY'
import re, sys
cli = open(sys.argv[1]).read().splitlines()
gates = open(sys.argv[2]).read().splitlines()
bad = []
def first(lines, pred):
    hit = [l for l in lines if pred(l)]
    return hit[0] if hit else None
def show(label, line):
    print(f"{label}: {(line[:300] + ('...' if len(line) > 300 else '')) if line else None!r}")
prefix = first(cli, lambda l: re.search(r"OSS_VERDICT_(\*|`)", l) and re.search(r"check", l, re.I))
show("docs/cli.md, the prefix checks do not get", prefix)
if not prefix:
    bad.append("docs/cli.md: no line names the OSS_VERDICT_ prefix and checks")
pw = first(cli, lambda l: "--store" in l and re.search(r"password", l, re.I))
show("docs/cli.md, --store and a password", pw)
if not pw:
    bad.append("docs/cli.md: no line holds --store and password")
jobs = first(cli, lambda l: re.search(r"limitation", l, re.I) and re.search(r"at a time|at once|--jobs", l, re.I))
show("docs/cli.md, the jobs limitation", jobs)
if not jobs:
    bad.append("docs/cli.md: no line says the verdict records how many checks ran at a time as a limitation")
gate = first(gates, lambda l: re.search(r"postgres", l, re.I) and "--store" in l and re.search(r"gate", l, re.I)
             and re.search(r"\b(never|not)\b", l, re.I))
show("docs/ci-and-gates.md, a direct Postgres store is not a gate", gate)
if not gate:
    bad.append("docs/ci-and-gates.md: no line says a direct Postgres store (--store) is never or not a gate")
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
