#!/bin/sh
# Against a server that authenticates, a CLI command with a token nobody
# holds exits 3, never 4, with one line saying the token is unknown, and
# freezes nothing.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
NEW="$W/new"; mkproj "$NEW" "true" "p-new"
unknown() { # NAME
  [ "$RC" = 3 ] || { fail "$1: exit $RC, want 3 $(cerr "$1")"; return 0; }
  [ "$(grep -c . "$W/$1.err")" = 1 ] || fail "$1: stderr is not one line: $(cerr "$1")"
  grep -qiE 'token' "$W/$1.err" && grep -qiE 'unknown|not recogni|unrecogni|invalid|not valid|not known|n.t know|not know|no credential|does not match|doesn.t match|no such token' "$W/$1.err" \
    || fail "$1: the line does not say the token is unknown: $(cerr "$1")"
}
tcli "$UNKNOWN" freeze freeze --server "$URL" --tenant "$T1" "$NEW"; unknown freeze
tcli "$UNKNOWN" run run --server "$URL" --tenant "$T1" --env "$ENVID" -q "$SP"; unknown run
tcli "$UNKNOWN" show show --server "$URL" --tenant "$T1" --env "$ENVID" "$SP"; unknown show
tcli "$UNKNOWN" outcome outcome "$VID" clean --server "$URL" --tenant "$T1"; unknown outcome
tcli "$UNKNOWN" rate rate --server "$URL" --tenant "$T1"; unknown rate
req GET "/v1/contracts/$T1/p-new/main/1" "$READER"; [ "$ST" = 404 ] || fail "a freeze with an unknown token was stored (HTTP $ST)"
finish
