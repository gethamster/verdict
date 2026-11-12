#!/bin/sh
# A label is opaque, but must say something short and printable; and a run
# given none records and prints what it did before the labels existed.
# One project and SQLite store.
#  - Each of these stops the run with exit 3 and exactly one line on stderr
#    that names where the label came from, with nothing on stdout, no check
#    run (the check appends to a log) and no attempt recorded:
#    `--model ""`, `--model "  "`, `--harness ""`, a model of 201 bytes, a
#    model of 101 two-byte characters, a harness holding a tab, a model
#    holding a newline, a model holding DEL (0x7f), OSS_VERDICT_MODEL of
#    spaces only, and OSS_VERDICT_HARNESS holding a tab. A bad harness stops
#    the run although the model is good.
#  - Then `run` with neither: exit 0, and the attempt holds no model and no
#    harness (NULL in the store). `show` after it prints no Attempt row, and
#    exactly what the run printed. A second project and store, run with
#    both labels, prints the same stdout as that run byte for byte: `run`
#    output does not change with the labels.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
DB="$W/s.db"; ST="sqlite://$DB"; P="$W/p"; RAN="$W/ran.log"; : > "$RAN"
project "$P" "echo ran >> $RAN"
cli f "$OV" freeze --store "$ST" "$P"; want f 0
# refused NAME FROM CMD...: CMD exits 3 with one stderr line naming FROM.
refused() {
  rn=$1; rfrom=$2; shift 2
  cli "$rn" "$@"; want "$rn" 3
  [ "$(lines "$W/$rn.err")" = 1 ] || fail "$rn: stderr is $(lines "$W/$rn.err") lines, want 1: $(cerr "$rn")"
  grep -qF -- "$rfrom" "$W/$rn.err" || fail "$rn: stderr does not name $rfrom: $(cerr "$rn")"
  [ ! -s "$W/$rn.out" ] || fail "$rn: stdout is not empty"
  [ "$(lines "$RAN")" = 0 ] || fail "$rn: a check ran"
  [ "$(rows "$DB" attempts)" = 0 ] || fail "$rn: an attempt was recorded"
}
TAB=$(printf 'a\tb'); NL=$(printf 'a\nb'); DEL=$(printf 'a\177b')
refused empty --model "$OV" run -q --store "$ST" --model "" "$P"
refused blank --model "$OV" run -q --store "$ST" --model "  " "$P"
refused hempty --harness "$OV" run -q --store "$ST" --harness "" "$P"
refused long --model "$OV" run -q --store "$ST" --model "$(python3 -I -c 'print("x" * 201)')" "$P"
refused wide --model "$OV" run -q --store "$ST" --model "$(python3 -I -c 'print("é" * 101)')" "$P"
refused tab --harness "$OV" run -q --store "$ST" --model ok --harness "$TAB" "$P"
refused newline --model "$OV" run -q --store "$ST" --model "$NL" "$P"
refused del --model "$OV" run -q --store "$ST" --model "$DEL" "$P"
refused vblank '$OSS_VERDICT_MODEL' env OSS_VERDICT_MODEL="   " "$OV" run -q --store "$ST" "$P"
refused vtab '$OSS_VERDICT_HARNESS' env OSS_VERDICT_HARNESS="$TAB" "$OV" run -q --store "$ST" "$P"

cli plain "$OV" run -q --store "$ST" --env e "$P"; want plain 0
same plain "model=None harness=None provider=None" "$(attempts "$DB")"
cli shown "$OV" show --store "$ST" --env e "$P"; want shown 0
grep -q 'Attempt' "$W/shown.out" && fail "shown: an Attempt row without labels"
cmp -s "$W/plain.out" "$W/shown.out" || fail "shown: show prints something else than the run did"
P2="$W/q/p"; project "$P2" "echo ran >> $RAN"
cli f2 "$OV" freeze --store "sqlite://$W/s2.db" "$P2"; want f2 0
cli labelled "$OV" run -q --store "sqlite://$W/s2.db" --env e --model m --harness h "$P2"; want labelled 0
# The evidence line holds how long the check took, which differs by run.
ms() { sed 's/[0-9][0-9]* ms/N ms/' "$1"; }
[ "$(ms "$W/plain.out")" = "$(ms "$W/labelled.out")" ] || fail "labelled: run prints something else with labels than without"
finish
