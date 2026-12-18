#!/bin/sh
# Every write route answers 401 with the JSON error envelope when the request
# carries no token, an unknown token, or no Bearer token at all; nothing is
# stored, and replaying another caller's write under its Idempotency-Key is
# still a 401, never a 200 replay.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
for a in - "$UNKNOWN" "Authorization: Basic $(printf 'u:%s' "$UNKNOWN" | base64)" "Authorization: $UNKNOWN" "Authorization: Bearer"; do
  case "$a" in -) w="no token" ;; "$UNKNOWN") w="an unknown token" ;; *) w="header '$(printf '%s' "$a" | cut -c1-22)…'" ;; esac
  req POST /v1/contracts "$a" "$(freeze_body "$T1" "$RAWP")"; wantst 401 "freeze with $w"
  req POST /v1/attempts "$a" "$(attempt_body "$RAWA" iss sub)"; wantst 401 "attempt with $w"
  req POST /v1/evidence "$a" "$(evidence_body "$EVD" iss sub)"; wantst 401 "evidence with $w"
  req POST /v1/verdicts "$a" "$(verdict_body "$VDG" "$ENVID" iss sub)"; wantst 401 "verdict with $w"
  req POST /v1/outcomes "$a" "$(outcome_body iss sub)"; wantst 401 "outcome with $w"
done
nothing_stored "after the 401s"
# A write the all-operations caller made, replayed with its key by nobody.
K="replay-$R"; BODY=$(freeze_body "$T1" "p-ok-$R")
req POST /v1/contracts "$ADMIN" "$BODY" "$K"
case "$ST" in 2*) ;; *) fail "setup: the all-operations token cannot freeze over HTTP: $ST $(head -c 200 "$B")" ;; esac
req POST /v1/contracts - "$BODY" "$K"; wantst 401 "a replay of a stored write with no token"
req POST /v1/contracts "$UNKNOWN" "$BODY" "$K"; wantst 401 "a replay of a stored write with an unknown token"
finish
