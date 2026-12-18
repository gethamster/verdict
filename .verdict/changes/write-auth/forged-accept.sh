#!/bin/sh
# The forged-accept attack fails. On a commit whose check fails, a credential
# bound to environments ["agent"], and one lacking verdict:issue, post a
# passing evidence and a verdict for ci-linux over raw HTTP. The gate's
# `show --commit HEAD --issued-by ci --env ci-linux` then does not exit 0, the
# honest ci run rejects (1), and the gate shows that reject (1). On a later
# passing commit the honest run accepts and the gate exits 0.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
CI=$(tok); AGENT=$(tok); AGENT2=$(tok); CI_ID="ci-$R"
serve api OSS_VERDICT_CREDENTIALS="$(with "$(cred_env "$CI_ID" "$T1" "$CI" "$ALL" '"ci-linux"'),$(cred_env "agent-$R" "$T1" "$AGENT" "$ALL" '"agent"'),$(cred "agent2-$R" "$T1" "$AGENT2" "$(without verdict:issue)")")"
P="$W/p"; mkproj "$P" "test -f ok.txt"
tcli "$CI" freeze freeze --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || { echo "FAIL: setup: ci freeze: $(cerr freeze)"; exit 1; }
req GET "/v1/contracts/$T1/p/main/1" "$READER"; CID=$(jget "$B" 'd["id"]')
tcli - digest run --store memory --format json -q "$P"; DIGA=$(jget "$W/digest.out" 'd["artifact_digest"]')
[ "$RC" = 1 ] || { echo "FAIL: setup: the commit's check should fail (exit $RC)"; exit 1; }
gate() { # NAME WANT
  tcli "$READER" "$1" show --server "$URL" --tenant "$T1" --commit HEAD --issued-by "$CI_ID" --env ci-linux "$P"
  echo "gate $1: exit $RC (want $2) $(cerr "$1")"
}
attack() { # TOKEN WHO
  req POST /v1/attempts "$1" "$(attempt_at "att-$2-$R" agent oss-verdict "$CI_ID")"; a1=$ST
  req POST /v1/attempts "$1" "$(attempt_at "att-$2-ci-$R" ci-linux oss-verdict "$CI_ID")"; a2=$ST
  for att in "att-$2-ci-$R" "att-$2-$R"; do
    req POST /v1/evidence "$1" "$(evidence_at "$DIGA" "$att" ci-linux pass oss-verdict "$CI_ID")"; e=$ST
  done
  req POST /v1/verdicts "$1" "$(verdict_body "$DIGA" ci-linux oss-verdict "$CI_ID")"; v=$ST
  echo "attack by $2: attempts $a1/$a2, evidence $e, verdict $v"
  case "$v" in 2*) fail "$2 issued a verdict for ci-linux (HTTP $v)" ;; esac
}
attack "$AGENT" agent
attack "$AGENT2" agent2
gate forged "not 0"; [ "$RC" != 0 ] || fail "the gate accepted the forged work"
tcli "$CI" honest run --server "$URL" --tenant "$T1" --env ci-linux -q "$P"
echo "honest ci run: exit $RC"
[ "$RC" = 1 ] || fail "the honest ci run on a failing commit: exit $RC, want 1 (reject) $(grep -m1 '^## ' "$W/honest.out") $(cerr honest)"
gate after-reject 1; [ "$RC" = 1 ] || fail "the gate after the honest reject: exit $RC, want 1"
touch "$P/ok.txt"; git -C "$P" add -A; git -C "$P" commit -qm pass
tcli "$CI" honest-pass run --server "$URL" --tenant "$T1" --env ci-linux -q "$P"
[ "$RC" = 0 ] || fail "the honest ci run on a passing commit: exit $RC, want 0 $(cerr honest-pass)"
gate after-accept 0; [ "$RC" = 0 ] || fail "the gate on the honestly accepted commit: exit $RC, want 0"
finish
