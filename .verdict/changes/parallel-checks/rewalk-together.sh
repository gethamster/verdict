#!/bin/sh
# The after-checks rewalk still catches changes when checks run together.
# Under a contract that says `parallel = true`, a check appends to a
# committed file 1 s in, after the checks beside it have started (and one
# has ended). The run exits 3 naming the file, and nothing is recorded: show
# finds no verdict and the store holds no attempt, evidence or verdict.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
P="$W/p"; mkdir -p "$P"
echo original > "$P/judged.txt"
contract "$P" p 'parallel = true' <<'EOT'
[[check]]
id = "early"
run = "sleep 0.5"

[[check]]
id = "changer"
run = "sleep 1; echo changed >> judged.txt"

[[check]]
id = "instant"
run = "true"

[[obligation]]
id = "early"
claim = "early passes"
falsifier = "it fails"
check = "early"

[[obligation]]
id = "changer"
claim = "changer passes"
falsifier = "it fails"
check = "changer"

[[obligation]]
id = "instant"
claim = "instant passes"
falsifier = "it fails"
check = "instant"
EOT
commit "$P"
S="sqlite://$W/s.db"
cli freeze "$OV" freeze --store "$S" "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr freeze)"; exit 1; }
cli run "$OV" run --store "$S" -q "$P"
echo "run: exit $RC in ${SECS}s: $(cerr run)"
[ "$RC" = 3 ] || fail "exit $RC, want 3"
grep -q 'judged\.txt' "$W/run.err" || fail "the error does not name judged.txt"
cli show "$OV" show --store "$S" "$P"
[ "$RC" = 2 ] || fail "show after the run: exit $RC, want 2 (no verdict) $(cerr show)"
n=$(held "$W/s.db")
[ "$n" = 0 ] || fail "the store holds $n attempt, evidence or verdict rows, want none"
finish
