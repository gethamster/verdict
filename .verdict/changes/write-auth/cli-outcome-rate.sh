#!/bin/sh
# The CLI's other server commands send the token too: `outcome` records an
# outcome with an outcome:write token and `rate` reads with a read token.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
authenticates
seed
tcli "$ADMIN" outcome outcome "$VID" clean --server "$URL" --tenant "$T1"; [ "$RC" = 0 ] || fail "outcome with the token: exit $RC $(cerr outcome)"
req GET "/v1/outcomes?tenant=$T1&verdict=$VID" "$READER"; wantst 200 "listing outcomes"
[ "$(jget "$B" 'len(d)')" = 1 ] || fail "the outcome is not on the server: $(head -c 200 "$B")"
tcli "$READER" rate rate --server "$URL" --tenant "$T1" --json; [ "$RC" = 0 ] || fail "rate with the read token: exit $RC $(cerr rate)"
finish
