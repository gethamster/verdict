#!/bin/sh
# Before running any check or writing anything, run asks /v1/whoami and
# refuses a token that cannot do the whole job: exit 3, one line naming the
# missing operation and saying "Nothing was recorded.", no check run, no
# evidence stored. A token that can runs the check and accepts.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
P="$W/p"; mkproj "$P" "sh $W/gated.sh"; touch "$GATE"
tcli "$ADMIN" freeze freeze --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || { echo "FAIL: setup: freeze: $(cerr freeze)"; exit 1; }
req GET "/v1/contracts/$T1/p/main/1" "$READER"; CID=$(jget "$B" 'd["id"]')
try() { # TOKEN NAME REGEX
  before=$(runs)
  tcli "$1" "$2" run --server "$URL" --tenant "$T1" --env "$ENVID" -q "$P"
  refused3 "$2" "$3"
  [ "$(runs)" = "$before" ] || fail "$2: the check ran before the refusal"
  req GET "/v1/evidence?tenant=$T1&contract=$CID" "$READER"
  [ "$ST" = 200 ] && [ "$(jget "$B" 'len(d)')" = 0 ] || fail "$2: evidence was stored: $(head -c 200 "$B")"
}
try "$NOVERDICT" no-verdict 'verdict:issue'
try "$NOEVIDENCE" no-evidence 'evidence:write'
try "$NOATTEMPT" no-attempt 'attempt:write'
try "$READER" read-only 'attempt:write|evidence:write|verdict:issue'
try "$NOREAD" no-read '(^|[^:a-z])read([^a-z]|$)'
before=$(runs)
tcli "$ADMIN" run run --server "$URL" --tenant "$T1" --env "$ENVID" -q "$P"
[ "$RC" = 0 ] || fail "run with the all-operations token: exit $RC $(cerr run)"
[ "$(runs)" != "$before" ] || fail "the all-operations run did not run the check"
finish
