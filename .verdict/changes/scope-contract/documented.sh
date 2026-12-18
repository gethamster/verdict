#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line holds "toml oss-verdict-contract" and ".md";
#  - docs/cli.md: some line says the document must hold exactly one such
#    block ("exactly one") and that otherwise the exit is 3;
#  - docs/cli.md: some line holds "contract source:" and "sha-256";
#  - skills/oss-verdict/SKILL.md: some line holds "toml oss-verdict-contract"
#    and ".md", and some line holds "contract source:" and "sha-256".
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md skills/oss-verdict/SKILL.md <<'PY'
import re, sys
cli, skill = (open(p).read().splitlines() for p in sys.argv[1:3])
has = lambda l, p: re.search(p, l, re.I)
block = lambda l: "toml oss-verdict-contract" in l and has(l, r"\.md\b")
line = lambda l: "contract source:" in l and has(l, r"sha-256")
checks = [
    ("block", cli, block, "docs/cli.md: no line describes the contract block of a .md file"),
    ("one", cli, lambda l: has(l, r"exactly one") and has(l, r"exits? 3"), "docs/cli.md: no line says exactly one block is required, else exit 3"),
    ("line", cli, line, "docs/cli.md: no line describes the contract source line"),
    ("skill block", skill, block, "SKILL.md: no line describes the contract block of a .md file"),
    ("skill line", skill, line, "SKILL.md: no line describes the contract source line"),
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
