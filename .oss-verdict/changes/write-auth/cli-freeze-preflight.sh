#!/bin/sh
# freeze needs read and contract:freeze. Lacking either, it exits 3 with one
# line naming the operation and "Nothing was recorded.", and nothing is
# frozen.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
try() { # TOKEN NAME PROJECT REGEX
  P="$W/$3"; mkproj "$P" "true" "$3"
  tcli "$1" "$2" freeze --server "$URL" --tenant "$T1" "$P"; refused3 "$2" "$4"
  req GET "/v1/contracts/$T1/$3/main/1" "$READER"; [ "$ST" = 404 ] || fail "$2: the contract was frozen (HTTP $ST)"
}
try "$NOREAD" no-read p-noread '(^|[^:a-z])read([^a-z]|$)'
try "$NOFREEZE" no-freeze p-nofreeze 'contract:freeze'
try "$READER" read-only p-readonly 'contract:freeze'
P="$W/ok"; mkproj "$P" "true" p-ok
tcli "$ADMIN" ok freeze --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || fail "freeze with read and contract:freeze: exit $RC $(cerr ok)"
finish
