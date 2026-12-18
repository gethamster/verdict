#!/bin/sh
# A known token answers 403 with the JSON error envelope on a write it may
# not make: one lacking that route's operation, a read-only token, or another
# organization's all-operations token. Nothing is stored, and replaying a
# stored write under its key is still a 403.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
try() { # TOKEN WHO
  req POST /v1/contracts "$1" "$(freeze_body "$T1" "$RAWP")"; wantst 403 "freeze by $2"
  req POST /v1/attempts "$1" "$(attempt_body "$RAWA" iss sub)"; wantst 403 "attempt by $2"
  req POST /v1/evidence "$1" "$(evidence_body "$EVD" iss sub)"; wantst 403 "evidence by $2"
  req POST /v1/verdicts "$1" "$(verdict_body "$VDG" "$ENVID" iss sub)"; wantst 403 "verdict by $2"
  req POST /v1/outcomes "$1" "$(outcome_body iss sub)"; wantst 403 "outcome by $2"
}
req POST /v1/contracts "$NOFREEZE" "$(freeze_body "$T1" "$RAWP")"; wantst 403 "freeze by a token without contract:freeze"
req POST /v1/attempts "$NOATTEMPT" "$(attempt_body "$RAWA" iss sub)"; wantst 403 "attempt by a token without attempt:write"
req POST /v1/evidence "$NOEVIDENCE" "$(evidence_body "$EVD" iss sub)"; wantst 403 "evidence by a token without evidence:write"
req POST /v1/verdicts "$NOVERDICT" "$(verdict_body "$VDG" "$ENVID" iss sub)"; wantst 403 "verdict by a token without verdict:issue"
req POST /v1/outcomes "$NOOUTCOME" "$(outcome_body iss sub)"; wantst 403 "outcome by a token without outcome:write"
try "$READER" "the read-only token"
try "$OTHER" "another organization's all-operations token"
nothing_stored "after the 403s"
K="replay-$R"; BODY=$(freeze_body "$T1" "p-ok-$R")
req POST /v1/contracts "$ADMIN" "$BODY" "$K"
case "$ST" in 2*) ;; *) fail "setup: the all-operations token cannot freeze over HTTP: $ST $(head -c 200 "$B")" ;; esac
req POST /v1/contracts "$READER" "$BODY" "$K"; wantst 403 "a replay of a stored freeze by the read-only token"
req POST /v1/contracts "$OTHER" "$BODY" "$K"; wantst 403 "a replay of a stored freeze by another organization"
finish
