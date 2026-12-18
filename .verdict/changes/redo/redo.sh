#!/bin/sh
# A verdict can be redone with a reason, keeping the earlier one, and the
# newest counts. On one SQLite store in this process (no tokens). Project f:
# check a appends a line to a counter file and passes only while a flag file
# exists (both outside the judged files); check b (true). Frozen first.
#  - r1 `run --env e1` without the flag: exit 1 (reject); a ran once.
#  - r2 the same: exit 1, a not run again (the files are judged).
#  - With the flag, d1 `run --env e1 --redo "the flag file was missing"`:
#    exit 0 (accept), a ran again, stdout holds the reason. `show --env e1`
#    exits 0, and its JSON has revision 2, revises r1's verdict id and
#    redo_reason "the flag file was missing". e1 holds two verdicts and two
#    attempts.
#  - r3 `run --env e1`: exit 0, a not run again.
#  - Without the flag, d2 `run --env e1 --redo "check again"`: exit 1, and
#    `show --env e1` exits 1 with revision 3 (the newest counts, whatever it
#    says).
#  - d3 `run --env e2 --redo "nothing here"` (no verdict in e2): exit 3,
#    a not run, nothing recorded for e2.
#  - d4 `run --env e1 --redo ""`: exit 3, a not run, still three verdicts.
. "$(dirname "$0")/../../lib/lib.sh"
OK="$W/ok"; RUNS_A="$W/a-runs"; : > "$RUNS_A"
F="$W/f"; { check a "echo x >> $RUNS_A; test -e $OK"; check b true; } | contract "$F" f; commit "$F"
DB="$W/s.db"; ST="sqlite://$DB"
cli f "$OV" freeze --store "$ST" "$F"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }
aran() { lines "$RUNS_A"; }
# json NAME KEY: KEY's value anywhere in NAME's stdout (JSON), or None.
json() { field "$W/$1.out" "$2"; }

cli r1 "$OV" run -q --store "$ST" --env e1 "$F"; want r1 1
cli s1 "$OV" show --store "$ST" --env e1 --format json "$F"
V1=$(json s1 id); echo "r1: verdict $V1; a ran $(aran)"
cli r2 "$OV" run -q --store "$ST" --env e1 "$F"; want r2 1
[ "$(aran)" = 1 ] || fail "r2 ran a again (a ran $(aran) times)"

touch "$OK"
cli d1 "$OV" run -q --store "$ST" --env e1 --redo "the flag file was missing" "$F"; want d1 0
echo "d1: exit $RC; a ran $(aran)"
[ "$(aran)" = 2 ] || fail "d1 did not run a again (a ran $(aran) times)"
grep -q 'the flag file was missing' "$W/d1.out" || fail "d1's report does not give the reason"
cli s2 "$OV" show --store "$ST" --env e1 --format json "$F"; want s2 0
echo "after d1: revision $(json s2 revision), revises $(json s2 revises), redo_reason $(json s2 redo_reason)"
[ "$(json s2 revision)" = 2 ] || fail "after d1, revision $(json s2 revision), want 2"
[ "$(json s2 revises)" = "$V1" ] || fail "after d1, revises $(json s2 revises), want $V1 (r1's verdict)"
[ "$(json s2 redo_reason)" = "the flag file was missing" ] || fail "after d1, redo_reason $(json s2 redo_reason)"
got=$(recorded "$DB" e1); echo "e1: $got"
[ "$got" = "2 attempts, 4 evidence, 2 verdicts" ] || fail "after d1 the store holds $got for e1, want 2 attempts, 4 evidence, 2 verdicts"

cli r3 "$OV" run -q --store "$ST" --env e1 "$F"; want r3 0
[ "$(aran)" = 2 ] || fail "r3 ran a again (a ran $(aran) times)"

rm "$OK"
cli d2 "$OV" run -q --store "$ST" --env e1 --redo "check again" "$F"; want d2 1
cli s3 "$OV" show --store "$ST" --env e1 --format json "$F"; want s3 1
[ "$(json s3 revision)" = 3 ] || fail "after d2, revision $(json s3 revision), want 3"

n=$(aran)
cli d3 "$OV" run -q --store "$ST" --env e2 --redo "nothing here" "$F"; want d3 3
[ "$(aran)" = "$n" ] || fail "d3 ran a"
got=$(recorded "$DB" e2); [ "$got" = "0 attempts, 0 evidence, 0 verdicts" ] || fail "d3 recorded $got for e2"
cli d4 "$OV" run -q --store "$ST" --env e1 --redo "" "$F"; want d4 3
[ "$(aran)" = "$n" ] || fail "d4 ran a"
[ "$(count "$DB" verdicts e1)" = 3 ] || fail "after d4, e1 holds $(count "$DB" verdicts e1) verdicts, want 3"
finish
