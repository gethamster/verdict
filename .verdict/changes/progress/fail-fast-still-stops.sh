#!/bin/sh
# Fail-fast still behaves as before with progress shown (no -q), and nothing
# on stderr gives a result to a check that was stopped or never started.
# Adapted from the fail-fast contract's stops-on-mandatory-fail.sh and
# later-checks-never-start.sh, run without -q:
#  1. Under `parallel = true`, a mandatory check, breaker, fails after
#     0.5 s while sleeper (first in the contract) would pass after 20 s,
#     writing a marker from a background subshell. With --fail-fast the run
#     exits 1 (reject); its Markdown and the stored verdict (read back with show) say it
#     stopped early and name sleeper; sleeper's obligation is unknown with no
#     evidence; the store holds one attempt, one verdict and evidence for
#     breaker only; and the marker never appears.
#  2. With --jobs 1 --fail-fast: first-ok passes, breaker2 fails behind a
#     mandatory obligation, and never3 would write a marker as it starts.
#     The run exits 1, never3's marker never appears, its obligation is
#     unknown with no evidence, and the stopped-early note names it.
# In both, no stderr line gives sleeper or never3 a result: a `pass(ed)` or
# `fail(ed)` nearest to its id on the line (see `claims` in common.sh). What
# the summary says about how the run ended is free.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
P1="$W/p1"; mkdir -p "$P1"
contract "$P1" p 'parallel = true' <<EOF
[[check]]
id = "sleeper"
run = "( sleep 20; touch $W/marker-1 ) & wait"

[[check]]
id = "breaker"
run = "sleep 0.5; exit 1"

[[obligation]]
id = "slow"
claim = "sleeper passes"
falsifier = "it fails"
check = "sleeper"

[[obligation]]
id = "soon"
claim = "breaker passes"
falsifier = "it fails"
check = "breaker"
EOF
commit "$P1"
P2="$W/p2"; mkdir -p "$P2"
contract "$P2" <<EOF
[[check]]
id = "first-ok"
run = "sleep 0.2"

[[check]]
id = "breaker2"
run = "exit 1"

[[check]]
id = "never3"
run = "touch $W/marker-2"

[[obligation]]
id = "first-ok"
claim = "first-ok passes"
falsifier = "it fails"
check = "first-ok"

[[obligation]]
id = "breaker2"
claim = "breaker2 passes"
falsifier = "it fails"
check = "breaker2"

[[obligation]]
id = "never3"
claim = "never3 passes"
falsifier = "it fails"
check = "never3"
EOF
commit "$P2"

S="sqlite://$W/s1.db"
cli freeze "$OV" freeze --store "$S" "$P1"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr freeze)"; exit 1; }
cli run-1 --lock "$OV" run --fail-fast --store "$S" "$P1"
echo "run 1 (--fail-fast, progress shown): exit $RC in ${SECS}s"
echo "run 1 stderr: $(cerr run-1)"
[ "$RC" = 1 ] || fail "run 1: exit $RC, want 1 (reject)"
claims "$W/run-1.err" sleeper sleeper,breaker
if [ "$RC" = 1 ]; then
  verdict "$W/run-1.out" --markdown --name "run 1 Markdown" --decision reject --stopped sleeper
  cli show-1 "$OV" show --store "$S" --format in-toto "$P1"
  [ "$RC" = 1 ] || fail "show after run 1: exit $RC, want 1 (the stored reject) $(cerr show-1)"
  verdict "$W/show-1.out" --name "run 1 stored" --decision reject --ob slow=unknown:0 \
    --ob soon=contradicted:1 --checks breaker --result breaker=fail --stopped sleeper
  r=$(tally "$W/s1.db")
  echo "run 1 store: $r"
  [ "$r" = "attempts 1 evidence 1 verdicts 1 checks breaker" ] \
    || fail "run 1: the store holds $r, want one attempt, one verdict and evidence for breaker only"
fi

cli run-2 "$OV" run --jobs 1 --fail-fast --store memory --format in-toto "$P2"
echo "run 2 (--jobs 1 --fail-fast, progress shown): exit $RC in ${SECS}s"
echo "run 2 stderr: $(cerr run-2)"
[ "$RC" = 1 ] || fail "run 2: exit $RC, want 1 (reject)"
claims "$W/run-2.err" never3 first-ok,breaker2,never3
if [ "$RC" = 1 ]; then
  verdict "$W/run-2.out" --name "run 2" --decision reject --ob first-ok=supported:1 \
    --ob breaker2=contradicted:1 --ob never3=unknown:0 --checks first-ok,breaker2 --stopped never3 --ran first-ok
fi
[ ! -e "$W/marker-2" ] || fail "run 2: never3 started after the failing check"

# The first marker would land 20 s after its check started, which was before
# its run ended.
sleep 21
[ ! -e "$W/marker-1" ] || fail "run 1: the stopped check ran to its end (its marker appeared): it was not stopped, or its process group outlived it"
finish
