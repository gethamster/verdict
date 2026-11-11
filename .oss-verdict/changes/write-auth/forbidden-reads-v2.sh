#!/bin/sh
# Tenant-scoped reads need read for that organization
# (403 with the envelope and none of the record otherwise). Trace routes
# (/v1/traces/status, /v1/traces/threads/...) need traces:read: read, and
# every v1 operation together, get 403; a traces:read token gets through
# (this store keeps no traces, so it answers 404 traces_not_kept or the like),
# and traces:read alone does not read records.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
TRACER=$(tok)
serve api OSS_VERDICT_CREDENTIALS="$(with "$(cred "tracer-$R" "$T1" "$TRACER" "$TRACES")")"
seed
ROUTES="/v1/contracts/$T1/p/main/1
/v1/attempts/$T1/$AID
/v1/evidence?tenant=$T1&contract=$CID
/v1/verdicts?tenant=$T1&decision_ref=ADR-1
/v1/verdicts/$T1/p/main/1/$DIG/$ENVID
/v1/outcomes?tenant=$T1&verdict=$VID
/v1/metrics/boomerang-rate?tenant=$T1"
for path in $ROUTES; do
  req GET "$path" "$NOREAD"; wantst 403 "GET $path by a token without read"
  if grep -qF "$DIG" "$B" || grep -qF "$AID" "$B"; then fail "GET $path by a token without read: the refusal carries the record"; fi
  req GET "$path" "$OTHER"; wantst 403 "GET $path by another organization's token"
  if grep -qF "$DIG" "$B" || grep -qF "$AID" "$B"; then fail "GET $path by another organization: the refusal carries the record"; fi
  req GET "$path" "$TRACER"; wantst 403 "GET $path by a traces:read-only token"
  req GET "$path" "$READER"; wantst 200 "GET $path by the read-only token"
done
for path in /v1/traces/status /v1/traces/threads/main; do
  req GET "$path" "$READER"; wantst 403 "GET $path by a read-only token"
  req GET "$path" "$ADMIN"; wantst 403 "GET $path by a token with every v1 operation but no traces:read"
  req GET "$path" "$TRACER"
  case "$ST" in 401|403|000) fail "GET $path by a traces:read token: HTTP $ST $(head -c 200 "$B")" ;; esac
done
finish
