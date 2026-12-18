#!/bin/sh
# Without --fail-fast (and with $OSS_VERDICT_FAIL_FAST unset) nothing stops
# early: the contract of stops-on-mandatory-fail.sh, which says `parallel =
# true`, runs every check to its end. The run takes at least the 20 s the slow check sleeps, exits 1
# (reject), the slow check's marker appears, and the stored verdict weighed
# evidence for both checks (a pass and a fail) and says nothing about
# stopping early. The store holds one attempt, one verdict and evidence for
# both checks.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
P="$W/p"; mkdir -p "$P"
contract "$P" p 'parallel = true' <<EOF
[[check]]
id = "slow-pass"
run = "( sleep 20; touch $W/marker ) & wait"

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
commit "$P"
S="sqlite://$W/s.db"
cli freeze "$OV" freeze --store "$S" "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr freeze)"; exit 1; }
cli run "$OV" run --store "$S" -q "$P"
echo "run (no --fail-fast): exit $RC in ${SECS}s: $(cerr run)"
[ "$RC" = 1 ] || fail "exit $RC, want 1 (reject)"
awk -v s="$SECS" 'BEGIN { exit !(s + 0 < 20) }' && fail "took ${SECS}s, less than the 20 s the slow check needs: it was stopped early"
[ -e "$W/marker" ] || fail "the slow check's marker is missing: it did not run to its end"
if [ "$RC" = 1 ]; then
  verdict "$W/run.out" --markdown --name "run Markdown" --decision reject --no-stop
  cli show "$OV" show --store "$S" --format in-toto "$P"
  [ "$RC" = 1 ] || fail "show after the run: exit $RC, want 1 (the stored reject) $(cerr show)"
  verdict "$W/show.out" --name "stored" --decision reject --ob slow=supported:1 --ob soon=contradicted:1 \
    --checks fails-soon,slow-pass --result slow-pass=pass --result fails-soon=fail --no-stop
  r=$(tally "$W/s.db")
  echo "store: $r"
  [ "$r" = "attempts 1 evidence 2 verdicts 1 checks fails-soon,slow-pass" ] \
    || fail "the store holds $r, want one attempt, one verdict and evidence for both checks"
fi
finish
