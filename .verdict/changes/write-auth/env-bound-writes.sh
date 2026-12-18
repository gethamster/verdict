#!/bin/sh
# A credential with "environments" may write attempts, evidence and verdicts
# only for those environment_id values: any other is a 403 with the envelope
# and nothing stored. Without "environments", any environment is allowed.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
AGENT=$(tok); CIL=$(tok)
serve api OSS_VERDICT_CREDENTIALS="$(with "$(cred_env "agent-$R" "$T1" "$AGENT" "$ALL" '"agent"'),$(cred_env "ci-$R" "$T1" "$CIL" "$ALL" '"ci-linux","ci-mac"')")"
seed
# Refused: another environment.
req POST /v1/attempts "$AGENT" "$(attempt_at "att-bad-$R" ci-linux iss sub)"; wantst 403 "an agent-bound attempt in ci-linux"
req GET "/v1/attempts/$T1/att-bad-$R" "$READER"; [ "$ST" = 404 ] || fail "the refused attempt was stored (HTTP $ST)"
req POST /v1/attempts "$AGENT" "$(attempt_at "att-ok-$R" agent iss sub)"
case "$ST" in 2*) ;; *) fail "an agent-bound attempt in agent: HTTP $ST $(head -c 200 "$B")" ;; esac
req POST /v1/evidence "$AGENT" "$(evidence_at "$EVD" "att-ok-$R" ci-linux pass iss sub)"; wantst 403 "agent-bound evidence in ci-linux"
req POST /v1/verdicts "$AGENT" "$(verdict_body "$VDG" ci-linux iss sub)"; wantst 403 "an agent-bound verdict in ci-linux"
req GET "/v1/verdicts/$T1/p/main/1/$VDG/ci-linux" "$READER"; [ "$ST" = 404 ] || fail "the refused verdict was stored (HTTP $ST)"
req GET "/v1/evidence?tenant=$T1&contract=$CID" "$READER"
grep -qF "$EVD" "$B" && fail "the refused evidence was stored"
req POST /v1/verdicts "$CIL" "$(verdict_body "$VDG" agent iss sub)"; wantst 403 "a ci-bound verdict in agent"
# Allowed: a listed environment, and any environment without the list.
req POST /v1/evidence "$AGENT" "$(evidence_at "$EVD" "att-ok-$R" agent pass iss sub)"
case "$ST" in 2*) ;; *) fail "agent-bound evidence in agent: HTTP $ST $(head -c 200 "$B")" ;; esac
req POST /v1/verdicts "$AGENT" "$(verdict_body "$VDG" agent iss sub)"
case "$ST" in 2*) ;; *) fail "an agent-bound verdict in agent: HTTP $ST $(head -c 200 "$B")" ;; esac
req POST /v1/verdicts "$CIL" "$(verdict_body "$VDG" ci-mac iss sub)"
case "$ST" in 2*) ;; *) fail "a verdict in ci-mac, the second listed environment: HTTP $ST $(head -c 200 "$B")" ;; esac
req POST /v1/verdicts "$ADMIN" "$(verdict_body "$VDG" "any-$R" iss sub)"
case "$ST" in 2*) ;; *) fail "a verdict by a credential without environments: HTTP $ST $(head -c 200 "$B")" ;; esac
finish
