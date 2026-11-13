#!/bin/sh
# A cost or a duration must be a number of 0 or more, and a kind a label.
# One project and SQLite store.
# Each of these stops the run with exit 3 and exactly one line on stderr
# that names where the value came from, with nothing on stdout, no check run
# (the check appends to a log) and no attempt recorded:
# `--cost-usd -1`, `--cost-usd inf`, `--cost-usd nan`, `--cost-usd 12s`,
# `--cost-usd ""`, `--duration-secs -0.5`, `--duration-secs soon`,
# OSS_VERDICT_COST_USD=abc, OSS_VERDICT_DURATION_SECS=-3, `--kind ""` and a
# kind holding a tab. A bad duration stops the run although the cost is good.
# Then the same run with `--cost-usd 0.25 --duration-secs 0`: exit 0, the
# check ran once, and the one attempt holds both.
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
TAB=$(printf 'a\tb')
refused negative --cost-usd "$OV" run -q --store "$ST" --cost-usd -1 "$P"
refused inf --cost-usd "$OV" run -q --store "$ST" --cost-usd inf "$P"
refused nan --cost-usd "$OV" run -q --store "$ST" --cost-usd nan "$P"
refused unit --cost-usd "$OV" run -q --store "$ST" --cost-usd 12s "$P"
refused empty --cost-usd "$OV" run -q --store "$ST" --cost-usd "" "$P"
refused dneg --duration-secs "$OV" run -q --store "$ST" --cost-usd 1 --duration-secs -0.5 "$P"
refused dtext --duration-secs "$OV" run -q --store "$ST" --duration-secs soon "$P"
refused vcost '$OSS_VERDICT_COST_USD' env OSS_VERDICT_COST_USD=abc "$OV" run -q --store "$ST" "$P"
refused vdur '$OSS_VERDICT_DURATION_SECS' env OSS_VERDICT_DURATION_SECS=-3 "$OV" run -q --store "$ST" "$P"
refused kempty --kind "$OV" run -q --store "$ST" --kind "" "$P"
refused ktab --kind "$OV" run -q --store "$ST" --kind "$TAB" "$P"

cli good "$OV" run -q --store "$ST" --cost-usd 0.25 --duration-secs 0 "$P"; want good 0
[ "$(lines "$RAN")" = 1 ] || fail "good: the check ran $(lines "$RAN") times, want 1"
same good "kind=None cost=0.25 duration=0.0" "$(work "$DB")"
finish
