#!/bin/sh
# A run that stops early still reads the files again after its checks and
# refuses changed ones, as every run does today. One check appends to a
# committed file at once and would pass after 3 s; a mandatory check fails
# after 0.5 s, under a contract that says `parallel = true`. With fail-fast
# on, the run exits 3 with an error naming the file, and nothing is
# recorded: show finds no verdict and the store holds no attempt, evidence,
# verdict or check run.
# Fail-fast is turned on with OSS_VERDICT_FAIL_FAST=1 (switch.sh pins that it
# works), so that this script also runs, and passes, on a CLI without it.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
P="$W/p"; mkdir -p "$P"
echo original > "$P/judged.txt"
contract "$P" p 'parallel = true' <<'EOF'
[[check]]
id = "changer"
run = "echo changed >> judged.txt; sleep 3"

[[check]]
id = "fails-soon"
run = "sleep 0.5; exit 1"

[[obligation]]
id = "changer"
claim = "changer passes"
falsifier = "it fails"
check = "changer"

[[obligation]]
id = "fails-soon"
claim = "fails-soon passes"
falsifier = "it fails"
check = "fails-soon"
EOF
commit "$P"
S="sqlite://$W/s.db"
cli freeze "$OV" freeze --store "$S" "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr freeze)"; exit 1; }
cli run env OSS_VERDICT_FAIL_FAST=1 "$OV" run --store "$S" -q "$P"
echo "run: exit $RC in ${SECS}s: $(cerr run)"
[ "$RC" = 3 ] || fail "exit $RC, want 3"
grep -q 'judged\.txt' "$W/run.err" || fail "the error does not name judged.txt"
cli show "$OV" show --store "$S" "$P"
[ "$RC" = 2 ] || fail "show after the run: exit $RC, want 2 (no verdict) $(cerr show)"
n=$(held "$W/s.db")
[ "$n" = 0 ] || fail "the store holds $n attempt, evidence or verdict rows, want none"
finish
