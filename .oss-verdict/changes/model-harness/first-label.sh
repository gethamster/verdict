#!/bin/sh
# A verdict keeps the labels of the run that made it: a later run of the
# same files does not relabel it. Attempts are insert-only, and a run that
# reprints a verdict records none. On one SQLite store.
# Project p: the standing contract of lib.sh's `three` (chk-alpha with
# inputs ["a"], chk-beta with inputs ["b/y"], chk-rest with none).
#  - r1: `run --model m1 --harness h1`: exit 0, all three checks run, one
#    attempt (m1, h1).
#  - r2: the same files, `run --model m2 --harness h2`: exit 0 and the same
#    verdict; no check runs; still one attempt and one verdict; stderr says
#    on one line that the model and the harness given were not recorded. `show` still
#    prints m1 and h1.
#  - r3: the same files, OSS_VERDICT_MODEL=m3 and no flag: the same, and the
#    line names the model only.
#  - r4: the same files with no label: stderr has no such line.
#  - r5: `other` changed, `run --model m5`: only chk-rest runs, the two
#    others' passes are reused. The run records its own attempt (m5, no
#    harness), and `show` prints m5: the label is of the run that judged
#    these files, whoever ran the reused checks. The first attempt is as it
#    was.
#  - r6: the files of r5, `run --redo again --model m6 --harness h6`: a new
#    revision with a third attempt (m6, h6), which `show` prints; the two
#    earlier attempts are as they were.
#  - r7: the files of r5, `run --redo again`, no label: the newest revision's
#    attempt has none, and `show` prints no Attempt row.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
DB="$W/s.db"; ST="sqlite://$DB"; P="$W/p"; RAN="$W/ran.log"; : > "$RAN"
tree "$P"; three "$P" "$RAN" "$W/ok"; : > "$W/ok"; commit "$P"
row() { cli "$1" "$OV" show --store "$ST" --env e "$P"; want "$1" 0; grep '^| Attempt |' "$W/$1.out" || true; }
A1="model='m1' harness='h1' provider=None"
cli f "$OV" freeze --store "$ST" "$P"; want f 0
cli r1 "$OV" run -q --store "$ST" --env e --model m1 --harness h1 "$P"; want r1 0
same "r1 ran" "chk-alpha,chk-beta,chk-rest" "$(ran "$RAN")"
same "r1 attempts" "$A1" "$(attempts "$DB")"

# again NAME WANT [VAR=VALUE] -- ARGS...: run the same files again; nothing
# runs or is recorded, and the stderr lines about labels are WANT.
again() {
  an=$1; awant=$2; shift 2
  avar=""
  if [ "$1" != -- ]; then avar=$1; shift; fi
  shift
  : > "$RAN"
  cli "$an" env $avar "$OV" run -q --store "$ST" --env e "$@" "$P"; want "$an" 0
  same "$an ran" "" "$(ran "$RAN")"
  same "$an attempts" "$A1" "$(attempts "$DB")"
  same "$an verdicts" 1 "$(verdicts "$DB")"
  same "$an note" "$awant" "$(sed -n 's/^.*: \(the [a-z ]* given [a-z]*\) not recorded: the verdict was made by an earlier run.*$/\1/p' "$W/$an.err")"
  cmp -s "$W/r1.out" "$W/$an.out" || fail "$an: the run prints another verdict than r1"
  same "$an show" '| Attempt | model `m1`, harness `h1` |' "$(row "$an-s")"
}
again r2 "the model and the harness given were" -- --model m2 --harness h2
again r3 "the model given was" OSS_VERDICT_MODEL=m3 --
again r4 "" --

: > "$RAN"; echo 1 > "$P/other"; recommit "$P" other
cli r5 "$OV" run -q --store "$ST" --env e --model m5 "$P"; want r5 0
same "r5 ran" "chk-rest" "$(ran "$RAN")"
A5="model='m5' harness=None provider=None"
same "r5 attempts" "$A1
$A5" "$(attempts "$DB")"
same "r5 show" '| Attempt | model `m5` |' "$(row r5-s)"

: > "$RAN"
cli r6 "$OV" run -q --store "$ST" --env e --redo again --model m6 --harness h6 "$P"; want r6 0
same "r6 ran" "chk-alpha,chk-beta,chk-rest" "$(ran "$RAN")"
same "r6 attempts" "$A1
$A5
model='m6' harness='h6' provider=None" "$(attempts "$DB")"
same "r6 show" '| Attempt | model `m6`, harness `h6` |' "$(row r6-s)"
grep -q '^| Revision | 2' "$W/r6-s.out" || fail "r6: show does not print revision 2"

cli r7 "$OV" run -q --store "$ST" --env e --redo again "$P"; want r7 0
same "r7 newest attempt" "model=None harness=None provider=None" "$(attempts "$DB" | tail -n 1)"
same "r7 show" "" "$(row r7-s)"
finish
