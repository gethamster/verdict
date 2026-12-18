#!/bin/sh
# The change is documented:
#  - docs/cli.md: some line (a paragraph is one line in the file) holds
#    `parallel = true` and "check" (any case);
#  - docs/cli.md: the line giving the default of `--jobs N` mentions
#    `parallel`;
#  - skills/oss-verdict/SKILL.md, which agents read before writing a
#    contract: some line holds `parallel = true`.
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md skills/oss-verdict/SKILL.md <<'PY'
import re, sys
cli = open(sys.argv[1]).read().splitlines()
skill = open(sys.argv[2]).read().splitlines()
bad = []
def first(lines, pred):
    hit = [l for l in lines if pred(l)]
    return hit[0] if hit else None
def show(label, line):
    print(f"{label}: {(line[:300] + ('...' if len(line) > 300 else '')) if line else None!r}")
opt = first(cli, lambda l: "parallel = true" in l and re.search(r"check", l, re.I))
show("docs/cli.md, parallel = true", opt)
if not opt:
    bad.append("docs/cli.md: no line holds `parallel = true` and check")
jobs = first(cli, lambda l: "`--jobs N`" in l)
show("docs/cli.md, the --jobs N default", jobs)
if not jobs or "parallel" not in jobs:
    bad.append("docs/cli.md: the line giving the default of `--jobs N` does not mention parallel")
sk = first(skill, lambda l: "parallel = true" in l)
show("SKILL.md, parallel = true", sk)
if not sk:
    bad.append("skills/oss-verdict/SKILL.md: no line holds `parallel = true`")
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
