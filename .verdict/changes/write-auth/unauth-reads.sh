#!/bin/sh
# Every read route (all but /health) answers 401 with the JSON error envelope,
# and none of the record, when the request carries no token, an unknown token
# or no Bearer token; the same reads work with a read token.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
ROUTES="/v1/contracts/$T1/p/main/1
/v1/attempts/$T1/$AID
/v1/evidence?tenant=$T1&contract=$CID
/v1/verdicts?tenant=$T1&decision_ref=ADR-1
/v1/verdicts/$T1/p/main/1/$DIG/$ENVID
/v1/outcomes?tenant=$T1&verdict=$VID
/v1/metrics/boomerang-rate?tenant=$T1
/v1/traces/status
/v1/traces/threads/main"
for path in $ROUTES; do
  for a in - "$UNKNOWN" "Authorization: Basic $(printf 'u:%s' "$UNKNOWN" | base64)" "Authorization: $UNKNOWN"; do
    case "$a" in -) w="no token" ;; "$UNKNOWN") w="an unknown token" ;; *) w="header '$(printf '%s' "$a" | cut -c1-22)…'" ;; esac
    req GET "$path" "$a"; wantst 401 "GET $path with $w"
    if grep -qF "$DIG" "$B" || grep -qF "$AID" "$B"; then fail "GET $path with $w: the refusal carries the record"; fi
  done
done
for path in "/v1/contracts/$T1/p/main/1" "/v1/attempts/$T1/$AID" "/v1/verdicts/$T1/p/main/1/$DIG/$ENVID" "/v1/outcomes?tenant=$T1&verdict=$VID"; do
  req GET "$path" "$READER"; wantst 200 "GET $path with the read token"
done
finish
