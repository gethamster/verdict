#!/bin/sh
# A --fail-fast run that stops nothing records exactly what a run without it
# records. Compared on the in-toto statements the runs print, without ids,
# timestamps and durations (compare-records.py):
# - accept: the parallel-checks same-record contract, where two checks behind
#   optional obligations fail (one by exit status, one by missing its expect
#   text) and every mandatory one passes; it says `parallel = true`, and
#   both runs use the default number of jobs;
# - reject, nothing left to stop: with --jobs 1, the failing mandatory check
#   is the last to start, so every check has ended when it fails.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
P1="$W/p1"; mkdir -p "$P1"
contract "$P1" p 'parallel = true' <<'EOF'
[[check]]
id = "slow-pass"
run = "sleep 1.5; echo slow-ok"
expect = "slow-ok"

[[check]]
id = "fast-fail"
run = "exit 3"

[[check]]
id = "mid-pass"
run = "sleep 0.5"

[[check]]
id = "no-expect"
run = "echo nope"
expect = "wanted"

[[obligation]]
id = "o1-slow"
claim = "slow-pass passes"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "o2-fast-fail"
claim = "fast-fail passes"
falsifier = "it fails"
check = "fast-fail"
mandatory = false

[[obligation]]
id = "o3-mid"
claim = "mid-pass passes"
falsifier = "it fails"
check = "mid-pass"

[[obligation]]
id = "o4-slow-again"
claim = "slow-pass passes, seen by a second obligation"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "o5-no-expect"
claim = "no-expect prints what it should"
falsifier = "it does not"
check = "no-expect"
mandatory = false
EOF
commit "$P1"
P2="$W/p2"; mkdir -p "$P2"
contract "$P2" <<'EOF'
[[check]]
id = "first-pass"
run = "sleep 0.2"

[[check]]
id = "opt-fail"
run = "exit 2"

[[check]]
id = "last-fail"
run = "exit 1"

[[obligation]]
id = "r1-first"
claim = "first-pass passes"
falsifier = "it fails"
check = "first-pass"

[[obligation]]
id = "r2-opt"
claim = "opt-fail passes"
falsifier = "it fails"
check = "opt-fail"
mandatory = false

[[obligation]]
id = "r3-last"
claim = "last-fail passes"
falsifier = "it fails"
check = "last-fail"
EOF
commit "$P2"

cli accept-normal "$OV" run --store memory --format in-toto -q "$P1"
echo "accept, without --fail-fast: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "accept, without --fail-fast: exit $RC, want 0 (accept) $(cerr accept-normal)"
cli accept-ff "$OV" run --fail-fast --store memory --format in-toto -q "$P1"
echo "accept, --fail-fast: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "accept, --fail-fast: exit $RC, want 0 (accept) $(cerr accept-ff)"
python3 -I "$HERE/compare-records.py" accept "$W/accept-normal.out" "$W/accept-ff.out" || FAILED=1

cli reject-normal "$OV" run --jobs 1 --store memory --format in-toto -q "$P2"
echo "reject, --jobs 1 without --fail-fast: exit $RC in ${SECS}s"
[ "$RC" = 1 ] || fail "reject, --jobs 1 without --fail-fast: exit $RC, want 1 (reject) $(cerr reject-normal)"
cli reject-ff "$OV" run --jobs 1 --fail-fast --store memory --format in-toto -q "$P2"
echo "reject, --jobs 1 --fail-fast: exit $RC in ${SECS}s"
[ "$RC" = 1 ] || fail "reject, --jobs 1 --fail-fast: exit $RC, want 1 (reject) $(cerr reject-ff)"
python3 -I "$HERE/compare-records.py" reject-last "$W/reject-normal.out" "$W/reject-ff.out" || FAILED=1
finish
