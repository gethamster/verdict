#!/bin/sh
# OSS_VERDICT_AUTH=none starts the server with no authentication, as before:
# writes and reads need no token, the CLI works without one, and the server
# logs a warning that it is unauthenticated.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve open OSS_VERDICT_AUTH=none
req GET /health -; wantst 200 "/health"
req POST /v1/contracts - "$(freeze_body "$T1" "$RAWP")"; wantst 202 "a freeze with no token"
req GET "/v1/contracts/$T1/$RAWP/x/1" -; wantst 200 "a read with no token"
P="$W/p"; mkproj "$P" "true"
tcli - freeze freeze --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || fail "CLI freeze with no token: exit $RC $(cerr freeze)"
tcli - run run --server "$URL" --tenant "$T1" -q "$P"; [ "$RC" = 0 ] || fail "CLI run with no token: exit $RC $(cerr run)"
tcli - show show --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || fail "CLI show with no token: exit $RC $(cerr show)"
grep -iE 'warn' "$LOG" | grep -qiE 'auth|token|credential' || fail "the log has no warning that the server runs without authentication"
finish
