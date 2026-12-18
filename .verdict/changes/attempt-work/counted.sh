#!/bin/sh
# `rate --by model|harness|kind` counts attempts by a label. One project and
# SQLite store; its check passes while the file f holds "good". Four runs,
# the file changed and committed before each:
#  1. good, `--model m1 --kind fix --cost-usd 0.01 --duration-secs 2`: accept;
#  2. bad, `--model m1 --kind fix --cost-usd 0.2`: reject (exit 1);
#  3. good, `--model m2 --kind feature --duration-secs 10`: accept;
#  4. good, no label: accept.
# Then the first verdict gets a boomerang outcome.
#  - `rate --by model --json` is exactly: by "model", since_days 30, and the
#    groups m1 (2 attempts, 1 accepted, 1 rejected, 1 boomerang, cost 0.21,
#    duration 2), m2 (1, 1, 0, 0, 0, 10) and (none) (1, 1, 0, 0, 0, 0), in
#    that order.
#  - `--by kind --json`: feature (1, 1, 0, 0, 0, 10), fix (2, 1, 1, 1, 0.21,
#    2), (none) (1, 1, 0, 0, 0, 0).
#  - `--by harness --since-days 7 --json`: since_days 7 and the one group
#    (none) (4, 3, 1, 1, 0.21, 12).
#  - Without --json, `--by model` prints a table that names m1, m2 and
#    (none), each on its own line.
#  - `rate` without --by exits 0 and prints the same before the four runs'
#    labels existed: its stdout does not name m1 or "Attempts".
#  - `--since-days` without --by, and `--by model --last 5`, are refused
#    (not exit 0) and print nothing on stdout.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
DB="$W/s.db"; ST="sqlite://$DB"; P="$W/p"
project "$P" "grep -q good f"
cli f "$OV" freeze --store "$ST" "$P"; want f 0
# step NAME EXIT TEXT [ARGS...]: f holds TEXT, committed, then run with ARGS.
step() {
  sn=$1; sexit=$2; echo "$3" > "$P/f"; shift 3
  recommit "$P" "$sn"
  cli "$sn" "$OV" run -q --store "$ST" "$@" "$P"; want "$sn" "$sexit"
}
step one 0 "good 1" --model m1 --kind fix --cost-usd 0.01 --duration-secs 2
step two 1 "bad" --model m1 --kind fix --cost-usd 0.2
step three 0 "good 3" --model m2 --kind feature --duration-secs 10
step four 0 "good 4"
[ "$(rows "$DB" attempts)" = 4 ] || fail "attempts: $(rows "$DB" attempts), want 4"
cli boom "$OV" outcome --store "$ST" 1 boomerang; want boom 0

# counts NAME WANT ARGS...: `rate ARGS --json` prints the JSON WANT.
counts() {
  cn=$1; cwant=$2; shift 2
  cli "$cn" "$OV" rate --store "$ST" --json "$@"; want "$cn" 0
  python3 -I - "$W/$cn.out" "$cwant" <<'PY' || fail "$cn: the counts differ"
import json, sys
got, want = json.load(open(sys.argv[1])), json.loads(sys.argv[2])
if got != want:
    print("got  %s\nwant %s" % (json.dumps(got, sort_keys=True), json.dumps(want, sort_keys=True)))
    sys.exit(1)
PY
}
g() { printf '{"key":"%s","attempts":%s,"accepted":%s,"rejected":%s,"boomerangs":%s,"cost_usd":%s,"duration_secs":%s}' "$@"; }
counts model "{\"by\":\"model\",\"since_days\":30,\"groups\":[$(g m1 2 1 1 1 0.21 2),$(g m2 1 1 0 0 0 10),$(g '(none)' 1 1 0 0 0 0)]}" --by model
counts kind "{\"by\":\"kind\",\"since_days\":30,\"groups\":[$(g feature 1 1 0 0 0 10),$(g fix 2 1 1 1 0.21 2),$(g '(none)' 1 1 0 0 0 0)]}" --by kind
counts harness "{\"by\":\"harness\",\"since_days\":7,\"groups\":[$(g '(none)' 4 3 1 1 0.21 12)]}" --by harness --since-days 7

cli table "$OV" rate --store "$ST" --by model; want table 0
for key in m1 m2 '(none)'; do
  [ "$(grep -cF -- "$key" "$W/table.out")" = 1 ] || fail "table: not one line names $key"
done
cli plain "$OV" rate --store "$ST"; want plain 0
grep -qE 'm1|Attempts' "$W/plain.out" && fail "plain: rate without --by prints the attempt counts"
cli since "$OV" rate --store "$ST" --since-days 7
[ "$RC" != 0 ] || fail "since: --since-days without --by was accepted"
[ ! -s "$W/since.out" ] || fail "since: stdout is not empty"
cli both "$OV" rate --store "$ST" --by model --last 5
[ "$RC" != 0 ] || fail "both: --by with --last was accepted"
[ ! -s "$W/both.out" ] || fail "both: stdout is not empty"
finish
