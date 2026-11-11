#!/bin/sh
# The convention is written down where the next person or agent will look (a
# paragraph is one line in these files; matches ignore case):
#  - docs/releasing.md: a line names source_paths and says a new file must be
#    added to it; a line names bin/oss-verdict as the archive's layout; a
#    line names linux/arm64; a line says images are named by digest; a line
#    says a tag does nothing;
#  - .agent/skills/release/SKILL.md exists with name `release`, and says the
#    functions take --platform, --source and --variables, that images are
#    named by digest, and never to tag;
#  - AGENTS.md lists the `release` skill.
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - <<'PY'
import os, re, sys
read = lambda p: open(p).read().splitlines() if os.path.isfile(p) else []
doc, skill, agents = read("docs/releasing.md"), read(".agent/skills/release/SKILL.md"), read("AGENTS.md")
has = lambda l, p: re.search(p, l, re.I)
checks = [
    ("source_paths", doc, lambda l: "source_paths" in l and has(l, r"must be added"), "docs/releasing.md: no line says a new file goes into source_paths"),
    ("layout", doc, lambda l: "bin/oss-verdict" in l and "LICENSE" in l, "docs/releasing.md: no line gives the archive's layout"),
    ("arm64", doc, lambda l: "linux/arm64" in l, "docs/releasing.md: no line names linux/arm64"),
    ("digest", doc, lambda l: has(l, r"by digest"), "docs/releasing.md: no line says images are named by digest"),
    ("tag", doc, lambda l: has(l, r"\btag\b.*does nothing"), "docs/releasing.md: no line says a tag does nothing"),
    ("skill name", skill, lambda l: l.strip() == "name: release", ".agent/skills/release/SKILL.md: missing, or not named release"),
    ("skill arguments", skill, lambda l: all(a in l for a in ("--platform", "--source", "--variables")), "the release skill does not name the three arguments"),
    ("skill digest", skill, lambda l: has(l, r"by digest"), "the release skill does not say images are named by digest"),
    ("skill tag", skill, lambda l: has(l, r"never tag"), "the release skill does not say never to tag"),
    ("listed", agents, lambda l: has(l, r"^See `\.agent/README\.md`.*`release`"), "AGENTS.md does not list the release skill"),
]
bad = []
for label, lines, pred, why in checks:
    hit = [l for l in lines if pred(l)]
    print(f"{label}: {(hit[0][:160] if hit else None)!r}")
    if not hit:
        bad.append(why)
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
