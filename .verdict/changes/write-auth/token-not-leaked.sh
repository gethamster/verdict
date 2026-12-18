#!/bin/sh
# No token (nor 24 characters of one) appears in the server's log at trace
# level, in any response body or header, or in anything the CLI prints, on
# success or refusal, for known, read-only, other-organization and unknown
# tokens alike.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
authenticates
P="$W/p"; mkproj "$P" "echo checking"
NEW="$W/new"; mkproj "$NEW" "true" "p-new"
tcli "$ADMIN" a-freeze freeze --server "$URL" --tenant "$T1" "$P"
[ "$RC" = 0 ] || fail "setup: freeze with the all-operations token: exit $RC $(cerr a-freeze)"
tcli "$ADMIN" a-run run --server "$URL" --tenant "$T1" --env "$ENVID" "$P"
[ "$RC" = 0 ] || fail "setup: run with the all-operations token: exit $RC $(cerr a-run)"
tcli "$ADMIN" a-rerun run --server "$URL" --tenant "$T1" --env "$ENVID" --format json "$P"
VID=$(jget "$W/a-rerun.out" 'd["id"]')
tcli "$ADMIN" a-show show --server "$URL" --tenant "$T1" --env "$ENVID" "$P"
tcli "$ADMIN" a-show-json show --server "$URL" --tenant "$T1" --env "$ENVID" --format json "$P"
tcli "$ADMIN" a-show-intoto show --server "$URL" --tenant "$T1" --env "$ENVID" --format in-toto "$P"
tcli "$ADMIN" a-outcome outcome "$VID" clean --server "$URL" --tenant "$T1"
tcli "$ADMIN" a-rate rate --server "$URL" --tenant "$T1"
tcli "$ADMIN" a-rate-json rate --server "$URL" --tenant "$T1" --json
tcli "$UNKNOWN" u-freeze freeze --server "$URL" --tenant "$T1" "$NEW"
tcli "$UNKNOWN" u-run run --server "$URL" --tenant "$T1" --env "$ENVID" "$P"
tcli "$UNKNOWN" u-show show --server "$URL" --tenant "$T1" --env "$ENVID" "$P"
tcli "$READER" r-freeze freeze --server "$URL" --tenant "$T1" "$NEW"
tcli "$READER" r-outcome outcome "$VID" boomerang --server "$URL" --tenant "$T1"
tcli "$OTHER" o-show show --server "$URL" --tenant "$T1" --env "$ENVID" "$P"
tcli "$NOREAD" n-show show --server "$URL" --tenant "$T1" --env "$ENVID" "$P"
for t in "$ADMIN" "$READER" "$UNKNOWN" "$OTHER" "$NOREAD"; do
  req GET "/v1/contracts/$T1/p/main/1" "$t"
  req GET "/v1/outcomes?tenant=$T1&verdict=$VID" "$t"
  req POST /v1/contracts "$t" "$(freeze_body "$T1" "$RAWP")"
  req POST /v1/outcomes "$t" "$(outcome_body iss sub)"
  req GET /v1/no-such-route "$t"
  req GET /health "$t"
done
req POST /v1/attempts "$ADMIN" '{"not": "an attempt"'
req POST /v1/attempts "$ADMIN" '{"not": "an attempt"}'
req GET "/v1/contracts/$T1/p/main/1" "Authorization: Basic $(printf 'u:%s' "$ADMIN" | base64)"
req GET "/v1/contracts/$T1/p/main/1" "Authorization: $ADMIN"
sleep 1
for name in ADMIN READER UNKNOWN OTHER NOREAD; do
  eval "t=\$$name"
  for part in "$t" "$(printf '%s' "$t" | cut -c5-28)" "$(printf '%s' "$t" | cut -c29-52)"; do
    hits=$(grep -lF -- "$part" "$LOG" "$W"/*.out "$W"/*.err "$W"/r*.json "$W"/r*.json.head 2>/dev/null || true)
    [ -z "$hits" ] || fail "the $name token appears in: $(for h in $hits; do basename "$h"; done | sort -u | tr '\n' ' ')"
  done
done
finish
