#!/bin/sh
# The change is documented (a paragraph is one line in these files; matches
# ignore case):
#  - docs/cli.md: the command table has a row for "oss-verdict extends OLD NEW";
#  - docs/cli.md: some line says the two must have the same `project` and
#    `thread`, else exit 3;
#  - docs/cli.md: some line says the `version` must be higher, and what two
#    files holding "the same contract" are;
#  - docs/cli.md: a table row says each of these "must be unchanged":
#    `claim` (with `falsifier`), `kind`, an obligation's `check`, `run`,
#    `expect`;
#  - docs/cli.md: a table row says each of these "may change": `origin`
#    (with `limitations` and `decision_ref`), `timeout_secs`, `parallel`;
#  - docs/cli.md: table rows give the rule for `mandatory`, `files` and
#    `inputs`;
#  - docs/cli.md: some line says a renamed `id` does not extend, some line
#    describes `--format json`, and some line gives the exit codes 0, 1
#    and 3;
#  - skills/oss-verdict/SKILL.md: some line holds "oss-verdict extends OLD
#    NEW" and says exits 0, 1 and 3.
# What the text says beyond that is for review.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - docs/cli.md skills/oss-verdict/SKILL.md <<'PY'
import re, sys
cli, skill = (open(p).read().splitlines() for p in sys.argv[1:3])
has = lambda l, p: re.search(p, l, re.I)
row = lambda l: l.startswith("|")
def rule(words, *fields):
    return lambda l: row(l) and has(l, words) and all("`%s`" % f in l.split("|")[1] for f in fields)
exits = lambda l: all(has(l, r"\b%s\b" % n) for n in ("0", "1", "3")) and has(l, r"exit")
checks = [
    ("command", cli, lambda l: row(l) and "`oss-verdict extends OLD NEW`" in l, "docs/cli.md: the command table has no row for extends"),
    ("one contract", cli, lambda l: "`project`" in l and "`thread`" in l and has(l, r"same") and has(l, r"exit 3"), "docs/cli.md: no line says the project and thread must be the same, else exit 3"),
    ("version", cli, lambda l: "`version`" in l and has(l, r"higher") and has(l, r"the same contract"), "docs/cli.md: no line gives the version rule and the same contract"),
    ("claim", cli, rule(r"must be unchanged", "claim", "falsifier"), "docs/cli.md: no row says claim and falsifier must be unchanged"),
    ("kind", cli, rule(r"must be unchanged", "kind"), "docs/cli.md: no row says kind must be unchanged"),
    ("check", cli, rule(r"must be unchanged", "check"), "docs/cli.md: no row says an obligation's check must be unchanged"),
    ("run", cli, rule(r"must be unchanged", "run"), "docs/cli.md: no row says run must be unchanged"),
    ("expect", cli, rule(r"must be unchanged", "expect"), "docs/cli.md: no row says expect must be unchanged"),
    ("mandatory", cli, rule(r"never back", "mandatory"), "docs/cli.md: no row gives the rule for mandatory"),
    ("described", cli, rule(r"may change", "origin", "limitations", "decision_ref"), "docs/cli.md: no row says origin, limitations and decision_ref may change"),
    ("timeout", cli, rule(r"may change", "timeout_secs"), "docs/cli.md: no row says timeout_secs may change"),
    ("parallel", cli, rule(r"may change", "parallel"), "docs/cli.md: no row says parallel may change"),
    ("files", cli, rule(r"stays listed", "files"), "docs/cli.md: no row gives the rule for files"),
    ("inputs", cli, rule(r"never cover less", "inputs"), "docs/cli.md: no row gives the rule for inputs"),
    ("renamed", cli, lambda l: has(l, r"renamed `id`") and has(l, r"does not extend"), "docs/cli.md: no line says a renamed id does not extend"),
    ("json", cli, lambda l: "`--format json`" in l and "`reasons`" in l and "`added_obligations`" in l, "docs/cli.md: no line describes --format json"),
    ("exits", cli, lambda l: has(l, r"extends") and exits(l), "docs/cli.md: no line gives the exit codes of extends"),
    ("skill", skill, lambda l: "`oss-verdict extends OLD NEW`" in l and exits(l), "SKILL.md: no line describes extends and its exit codes"),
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
