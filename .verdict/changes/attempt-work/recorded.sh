#!/bin/sh
# `run --kind TEXT --cost-usd NUMBER --duration-secs NUMBER` records them on
# the attempt the run makes, as its kind, cost_usd and duration_secs. Each
# project is its own SQLite store with one attempt.
#  - a: `--kind fix --cost-usd 0.25 --duration-secs 90`: exit 0; the attempt
#    holds all three, the amounts as numbers.
#  - b: OSS_VERDICT_KIND=vk OSS_VERDICT_COST_USD=1.5
#    OSS_VERDICT_DURATION_SECS=7, no flags: all three from the variables.
#  - c: the variables as in b, with `--cost-usd 0`: the flag wins for the
#    cost (0 is recorded, not absent), the variables give the other two.
#  - d: `--kind only`: the kind alone; the amounts are absent.
#  - e: the three variables set but empty: as not given, all absent.
#  - r: a check that fails, with the three flags: the run rejects (exit 1)
#    and its attempt holds them.
#  - `show` on a prints one Attempt row that holds kind `fix`, cost_usd
#    `0.25` and duration_secs `90`; on d the row holds the kind and neither
#    amount; on e there is no Attempt row.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
# judged NAME EXIT RUN [VAR=VALUE...] -- [ARGS...]: a new project NAME whose
# check is RUN, and its store, frozen, then run with these variables and
# arguments; the run exits EXIT.
judged() {
  jn=$1; jexit=$2; jrun=$3; shift 3
  jvars=""
  while [ "$1" != -- ]; do jvars="$jvars $1"; shift; done
  shift
  project "$W/$jn" "$jrun"
  cli "$jn-f" "$OV" freeze --store "sqlite://$W/$jn.db" "$W/$jn"; want "$jn-f" 0
  # $jvars is split into words on purpose (no value here holds a space).
  cli "$jn" env $jvars "$OV" run -q --store "sqlite://$W/$jn.db" "$@" "$W/$jn"; want "$jn" "$jexit"
}
VARS="OSS_VERDICT_KIND=vk OSS_VERDICT_COST_USD=1.5 OSS_VERDICT_DURATION_SECS=7"
judged a 0 true -- --kind fix --cost-usd 0.25 --duration-secs 90
same a "kind='fix' cost=0.25 duration=90.0" "$(work "$W/a.db")"
judged b 0 true $VARS --
same b "kind='vk' cost=1.5 duration=7.0" "$(work "$W/b.db")"
judged c 0 true $VARS -- --cost-usd 0
same c "kind='vk' cost=0.0 duration=7.0" "$(work "$W/c.db")"
judged d 0 true -- --kind only
same d "kind='only' cost=None duration=None" "$(work "$W/d.db")"
judged e 0 true OSS_VERDICT_KIND= OSS_VERDICT_COST_USD= OSS_VERDICT_DURATION_SECS= --
same e "kind=None cost=None duration=None" "$(work "$W/e.db")"
judged r 1 false -- --kind fix --cost-usd 0.2 --duration-secs 12
same r "kind='fix' cost=0.2 duration=12.0" "$(work "$W/r.db")"

# row NAME: the Attempt rows `show` prints for project NAME.
row() {
  cli "$1-s" "$OV" show --store "sqlite://$W/$1.db" "$W/$1"; want "$1-s" 0
  grep 'Attempt' "$W/$1-s.out" || true
}
A=$(row a)
[ "$(printf '%s\n' "$A" | grep -c .)" = 1 ] || fail "show a: not one Attempt row: [$A]"
for part in 'kind `fix`' 'cost_usd `0.25`' 'duration_secs `90`'; do
  printf '%s' "$A" | grep -qF -- "$part" || fail "show a: the Attempt row lacks [$part]: [$A]"
done
D=$(row d)
printf '%s' "$D" | grep -qF 'kind `only`' || fail "show d: the Attempt row lacks the kind: [$D]"
printf '%s' "$D" | grep -qE 'cost_usd|duration_secs' && fail "show d: the Attempt row holds an amount: [$D]"
E=$(row e)
[ -z "$E" ] || fail "show e: an Attempt row with nothing recorded: [$E]"
finish
