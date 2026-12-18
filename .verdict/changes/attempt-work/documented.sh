#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line holds "--kind", "--cost-usd" and
#    "--duration-secs", and "OSS_VERDICT_KIND", "OSS_VERDICT_COST_USD" and
#    "OSS_VERDICT_DURATION_SECS";
#  - docs/cli.md: some line holds "0 or more" and "exit 3";
#  - docs/cli.md: some line says a reject records them too: it holds
#    "reject" and "attempt" and "records them";
#  - docs/cli.md: some line holds "--by model", "--since-days" and "(none)";
#  - docs/cli.md: some line holds "--json" and "boomerangs";
#  - docs/server.md: some line holds "/v1/metrics/attempts";
#  - skills/oss-verdict/SKILL.md: some line holds "--kind" and "rate --by".
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md docs/server.md skills/oss-verdict/SKILL.md <<'PY'
import re, sys
cli, server, skill = (open(p).read().splitlines() for p in sys.argv[1:4])
def all_of(*pats):
    return lambda l: all(re.search(p, l, re.I) for p in pats)
checks = [
    ("flags", cli, all_of("--kind", "--cost-usd", "--duration-secs", "OSS_VERDICT_KIND", "OSS_VERDICT_COST_USD", "OSS_VERDICT_DURATION_SECS"), "docs/cli.md: no line describes the three flags with their variables"),
    ("limits", cli, all_of("0 or more", "exit 3"), "docs/cli.md: no line says what a cost or a duration may be"),
    ("reject", cli, all_of("reject", "attempt", "records them"), "docs/cli.md: no line says a reject records them too"),
    ("by", cli, all_of("--by model", "--since-days", r"\(none\)"), "docs/cli.md: no line describes rate --by"),
    ("json", cli, all_of("--json", "boomerangs"), "docs/cli.md: no line gives the JSON of rate --by"),
    ("server", server, all_of("/v1/metrics/attempts"), "docs/server.md: no line describes the endpoint"),
    ("skill", skill, all_of("--kind", "rate --by"), "skills/oss-verdict/SKILL.md: no line describes the flags and rate --by"),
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
