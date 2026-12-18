#!/bin/sh
# Idempotency is scoped by credential, not by caller: two credentials with the
# same caller_id in one organization never replay or collide with each
# other's Idempotency-Keys, while each still replays its own.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
A1=$(tok); A2=$(tok)
serve api OSS_VERDICT_CREDENTIALS="$(with "$(cred "ci-$R" "$T1" "$A1" "$ALL"),$(cred "ci-$R" "$T1" "$A2" "$ALL")")"
seed
O=$(outcome_body iss sub)
req POST /v1/outcomes "$A1" "$O" "o-$R"; wantst 202 "the first credential's outcome"
req POST /v1/outcomes "$A2" "$O" "o-$R"; wantst 202 "the second credential's identical outcome under the same key (a replay of the first's)"
grep -q '"replayed"' "$B" && fail "the second credential got the first credential's replay"
req POST /v1/outcomes "$A1" "$O" "o-$R"; wantst 200 "the first credential replaying its own outcome"
req GET "/v1/outcomes?tenant=$T1&verdict=$VID" "$READER"
[ "$(jget "$B" 'len(d)')" = 2 ] || fail "want 2 outcomes, one per credential: $(head -c 300 "$B")"
req POST /v1/attempts "$A1" "$(attempt_at "att-a1-$R" "$ENVID" iss sub)" "a-$R"; wantst 202 "the first credential's attempt"
req POST /v1/attempts "$A2" "$(attempt_at "att-a2-$R" "$ENVID" iss sub)" "a-$R"; wantst 202 "the second credential's different attempt under the same key"
req GET "/v1/attempts/$T1/att-a2-$R" "$READER"; wantst 200 "the second credential's attempt is stored"
finish
