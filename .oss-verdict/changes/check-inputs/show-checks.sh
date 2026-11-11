#!/bin/sh
# `show --checks` says what a run would do with each check now, and
# `show -q` prints nothing. On one SQLite store, with reuse.sh's project p
# (chk-alpha inputs ["a"], chk-beta inputs ["b/y"], chk-rest none). With
# --checks, stdout has exactly one non-empty line per check, starting with
# the check's id and a space, then one word: `judged` when the files
# already have a verdict (no check would run), `reuse` when a run would
# reuse the check's recorded pass, `run` when a run would run it. The exit
# code is show's own. Nothing is recorded by show.
#  - Frozen, never run: exit 2; every check `run`.
#  - After a run: exit 0; every check `judged`.
#  - `other` changed: exit 2; chk-alpha and chk-beta `reuse`, chk-rest `run`.
#  - a/x changed too: chk-alpha `run`, chk-beta `reuse`, chk-rest `run`.
#  - `show -q` there: exit 2 and nothing on stdout; after a run, exit 0 and
#    nothing on stdout.
. "$(dirname "$0")/../../lib/lib.sh"
L="$W/log"; : > "$L"; OK="$W/ok"; touch "$OK"
P="$W/p"; mkdir -p "$P"; tree "$P"; three "$P" "$L" "$OK"; commit "$P"
DB="$W/s.db"; ST="sqlite://$DB"
cli f "$OV" freeze --store "$ST" "$P"
[ "$RC" = 0 ] || { echo "FAIL: freeze with inputs: exit $RC $(cerr f)"; exit 1; }
# says NAME EXIT ALPHA BETA REST: `show --checks` exits EXIT with these words.
says() {
  cli "$1" "$OV" show --store "$ST" --checks "$P"
  echo "$1: exit $RC: $(tr '\n' ';' < "$W/$1.out")"
  [ "$RC" = "$2" ] || fail "$1: exit $RC, want $2 $(cerr "$1")"
  n=$(grep -c . "$W/$1.out" || true)
  [ "$n" = 3 ] || fail "$1: stdout has $n non-empty lines, want 3"
  for pair in "chk-alpha $3" "chk-beta $4" "chk-rest $5"; do
    grep -qix "$pair" "$W/$1.out" || fail "$1: no line \"$pair\""
  done
}
says c0 2 run run run
[ -z "$(ran "$L")" ] || fail "show --checks ran a check"
cli r1 "$OV" run -q --store "$ST" "$P"; want r1 0
says c1 0 judged judged judged
echo 1 > "$P/other"; recommit "$P" other
says c2 2 reuse reuse run
echo 1 > "$P/a/x"; recommit "$P" ax
says c3 2 run reuse run
[ "$(rows "$DB" verdicts)" = 1 ] || fail "show stored a verdict ($(rows "$DB" verdicts) in all)"
[ "$(rows "$DB" evidence)" = 3 ] || fail "show stored evidence ($(rows "$DB" evidence) in all)"

cli q1 "$OV" show -q --store "$ST" "$P"; want q1 2
[ ! -s "$W/q1.out" ] || fail "show -q printed on stdout with no verdict: $(head -c 200 "$W/q1.out")"
cli r2 "$OV" run -q --store "$ST" "$P"; want r2 0
cli q2 "$OV" show -q --store "$ST" "$P"; want q2 0
[ ! -s "$W/q2.out" ] || fail "show -q printed on stdout: $(head -c 200 "$W/q2.out")"
finish
