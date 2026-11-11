#!/bin/sh
# /health answers 200 with no token on a server that authenticates every
# other route.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
authenticates
req GET /health -; wantst 200 "/health with no token"
[ "$ST" = 200 ] && { [ "$(jget "$B" 'd.get("status")')" = ok ] || fail "/health body is not status ok: $(head -c 200 "$B")"; }
finish
