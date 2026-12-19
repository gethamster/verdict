#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: some line holds "--contract" and says it may be given
#    "more than once";
#  - docs/cli.md: some line says the same file given "twice" is exit 3;
#  - docs/cli.md: some line holds "contract source:" and says there is one
#    per document "in the order given";
#  - skills/verdict/SKILL.md: some line holds "--contract" and "once per
#    document", and says when the exit is 3.
#  - Both `verdict run --help` and the compatibility command's help say
#    `--contract` may be given "more than once" (line ends read as spaces).
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
cargo build -q --locked -p verdict -p oss-verdict-cli
HELP=$(mktemp -d "${TMPDIR:-/tmp}/verdict-help-XXXXXX")
trap 'rm -rf "$HELP"' EXIT
for binary in verdict oss-verdict; do
    "${CARGO_TARGET_DIR:-target}/debug/$binary" run --help > "$HELP/$binary" 2>&1
done
python3 -I - docs/cli.md skills/verdict/SKILL.md "$HELP/verdict" "$HELP/oss-verdict" <<'PY'
import re, sys
cli, skill = (open(p).read().splitlines() for p in sys.argv[1:3])
has = lambda l, p: re.search(p, l, re.I)
checks = [
    ("repeat", cli, lambda l: "--contract" in l and has(l, r"more than once"), "docs/cli.md: no line says --contract may be given more than once"),
    ("twice", cli, lambda l: has(l, r"twice") and has(l, r"exits? 3"), "docs/cli.md: no line says the same file twice is exit 3"),
    ("line", cli, lambda l: "contract source:" in l and has(l, r"in the order given"), "docs/cli.md: no line says each document gets its contract source line, in the order given"),
    ("skill", skill, lambda l: "--contract" in l and has(l, r"once per document") and has(l, r"exits? 3"), "SKILL.md: no line says to pass --contract once per document, and when the exit is 3"),
]
for path in sys.argv[3:]:
    binary = path.split("/")[-1]
    help_text = [" ".join(open(path).read().split())]
    checks.append((binary, help_text, lambda l: has(l, r"--contract") and has(l, r"more than once"), f"{binary} run --help does not say --contract may be given more than once"))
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
