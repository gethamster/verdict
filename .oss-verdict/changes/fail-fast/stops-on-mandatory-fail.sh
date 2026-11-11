#!/bin/sh
# With --fail-fast, a mandatory check that fails stops the run at once and it
# rejects. A check behind a mandatory obligation fails after 0.5 s while
# another (first in the contract) would pass after 20 s, writing a marker
# from a background subshell. The run exits 1 (reject); its
# Markdown and the stored verdict (read back with show) say it stopped early
# and name the stopped check; that check's obligation is unknown with no
# evidence; the store holds one attempt, one verdict and evidence for the
# failing check only; and the marker never appears, so the stopped check's
# whole process group was killed. The same holds when the failing check is
# named first by an optional obligation and then by a mandatory one.
# The scenario's contracts say `parallel = true`, so their checks run at
# once; could not run (127) on a machine whose default is below 2 checks
# at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
together 2
P1="$W/p1"; mkdir -p "$P1"
contract "$P1" p 'parallel = true' <<EOF
[[check]]
id = "slow-pass"
run = "( sleep 20; touch $W/marker-1 ) & wait"

[[check]]
id = "fails-soon"
run = "sleep 0.5; exit 1"

[[obligation]]
id = "slow"
claim = "slow-pass passes"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "soon"
claim = "fails-soon passes"
falsifier = "it fails"
check = "fails-soon"
EOF
commit "$P1"
P2="$W/p2"; mkdir -p "$P2"
contract "$P2" p 'parallel = true' <<EOF
[[check]]
id = "shared-fail"
run = "sleep 0.5; exit 1"

[[check]]
id = "slow-pass-2"
run = "( sleep 20; touch $W/marker-2 ) & wait"

[[obligation]]
id = "shared-opt"
claim = "shared-fail passes, seen by an optional obligation"
falsifier = "it fails"
check = "shared-fail"
mandatory = false

[[obligation]]
id = "slow-2"
claim = "slow-pass-2 passes"
falsifier = "it fails"
check = "slow-pass-2"

[[obligation]]
id = "shared-mand"
claim = "shared-fail passes, seen by a mandatory obligation"
falsifier = "it fails"
check = "shared-fail"
EOF
commit "$P2"

S="sqlite://$W/s1.db"
cli freeze "$OV" freeze --store "$S" "$P1"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr freeze)"; exit 1; }
cli run-1 --lock "$OV" run --fail-fast --store "$S" -q "$P1"
echo "run 1 (--fail-fast): exit $RC in ${SECS}s: $(cerr run-1)"
[ "$RC" = 1 ] || fail "run 1: exit $RC, want 1 (reject)"
if [ "$RC" = 1 ]; then
  verdict "$W/run-1.out" --markdown --name "run 1 Markdown" --decision reject --stopped slow-pass
  cli show-1 "$OV" show --store "$S" --format in-toto "$P1"
  [ "$RC" = 1 ] || fail "show after run 1: exit $RC, want 1 (the stored reject) $(cerr show-1)"
  verdict "$W/show-1.out" --name "run 1 stored" --decision reject --ob slow=unknown:0 \
    --ob soon=contradicted:1 --checks fails-soon --result fails-soon=fail --stopped slow-pass
  r=$(tally "$W/s1.db")
  echo "run 1 store: $r"
  [ "$r" = "attempts 1 evidence 1 verdicts 1 checks fails-soon" ] \
    || fail "run 1: the store holds $r, want one attempt, one verdict and evidence for fails-soon only"
fi

cli run-2 --lock "$OV" run --fail-fast --store memory --format in-toto -q "$P2"
echo "run 2 (--fail-fast, failing check shared by an optional and a mandatory obligation): exit $RC in ${SECS}s: $(cerr run-2)"
[ "$RC" = 1 ] || fail "run 2: exit $RC, want 1 (reject)"
if [ "$RC" = 1 ]; then
  verdict "$W/run-2.out" --name "run 2" --decision reject --ob shared-opt=contradicted:1 \
    --ob slow-2=unknown:0 --ob shared-mand=contradicted:1 --checks shared-fail --stopped slow-pass-2
fi

# Each marker would land 20 s after its check started, which was before its
# run ended.
sleep 21
[ ! -e "$W/marker-1" ] || fail "run 1: the stopped check ran to its end (its marker appeared): it was not stopped, or its process group outlived it"
[ ! -e "$W/marker-2" ] || fail "run 2: the stopped check ran to its end (its marker appeared)"
finish
