#!/bin/sh
# Both changes are documented where --jobs and "could not run" are:
#  - `oss-verdict run --help`: the --jobs option's text (from its
#    `--jobs <N>` up to the next option) mentions memory;
#  - docs/cli.md: the paragraph (one line in the file) that gives the
#    default of `--jobs N` mentions memory; and some paragraph says the run
#    stops when the machine runs out of memory (`out of memory` or `OOM`,
#    any case) and that this is detected on Linux only (`Linux` in the same
#    paragraph);
#  - skills/oss-verdict/SKILL.md, which AGENTS.md says to update with any
#    change to the exit codes: its line on exit 3 mentions memory among the
#    causes.
# What the text says beyond that is for review.
. "$(dirname "$0")/../../lib/lib.sh"
cli help "$OV" run --help
want help 0
python3 -I - "$W/help.out" docs/cli.md skills/oss-verdict/SKILL.md <<'PY' || FAILED=1
import re, sys
bad = []
help_text = open(sys.argv[1]).read()
m = re.search(r"^\s*(-j, )?--jobs <N>(.*?)(?=\n\s+-{1,2}[a-z]|\Z)", help_text, re.S | re.M)
jobs = m.group(0) if m else ""
print("run --help, --jobs: %r" % " ".join(jobs.split())[:400])
if "memory" not in jobs.lower():
    bad.append("run --help: the --jobs text does not mention memory")
cli = open(sys.argv[2]).read().splitlines()
para = [l for l in cli if "`--jobs N`" in l]
print("docs/cli.md, --jobs: %r" % (para[0][:400] if para else None))
if not para or "memory" not in para[0].lower():
    bad.append("docs/cli.md: the paragraph giving the default of `--jobs N` does not mention memory")
oom = [l for l in cli if re.search(r"out of memory|\boom\b", l, re.I) and "linux" in l.lower()]
print("docs/cli.md, out of memory on Linux: %r" % (oom[0][:400] if oom else None))
if not oom:
    bad.append("docs/cli.md: no paragraph says the run stops when the machine runs out of memory, on Linux only")
skill = [l for l in open(sys.argv[3]).read().splitlines() if re.match(r"\s*- `3`", l)]
print("SKILL.md, exit 3: %r" % (skill[0][:400] if skill else None))
if not skill or "memory" not in skill[0].lower():
    bad.append("skills/oss-verdict/SKILL.md: the line on exit 3 does not mention memory")
for b in bad:
    print("FAIL: " + b)
sys.exit(1 if bad else 0)
PY
finish
