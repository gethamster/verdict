#!/bin/sh
# Against a server that authenticates, every CLI command run with no token
# (unset or empty) exits 3, never 4, with one line saying the token is
# missing, and freezes nothing.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
NEW="$W/new"; mkproj "$NEW" "true" "p-new"
missing() { # NAME
  [ "$RC" = 3 ] || { fail "$1: exit $RC, want 3 $(cerr "$1")"; return 0; }
  [ "$(grep -c . "$W/$1.err")" = 1 ] || fail "$1: stderr is not one line: $(cerr "$1")"
  grep -qiE 'token' "$W/$1.err" && grep -qiE 'missing|not set|no token|no \$?OSS_VERDICT_TOKEN|unset|required|needs? a token|without a token|empty|set \$?OSS_VERDICT_TOKEN' "$W/$1.err" \
    || fail "$1: the line does not say the token is missing: $(cerr "$1")"
}
for how in unset empty; do
  if [ "$how" = unset ]; then T=-; else T=""; fi
  tcli "$T" "freeze-$how" freeze --server "$URL" --tenant "$T1" "$NEW"; missing "freeze-$how"
  tcli "$T" "run-$how" run --server "$URL" --tenant "$T1" --env "$ENVID" -q "$SP"; missing "run-$how"
  tcli "$T" "show-$how" show --server "$URL" --tenant "$T1" --env "$ENVID" "$SP"; missing "show-$how"
  tcli "$T" "outcome-$how" outcome "$VID" clean --server "$URL" --tenant "$T1"; missing "outcome-$how"
  tcli "$T" "rate-$how" rate --server "$URL" --tenant "$T1"; missing "rate-$how"
done
req GET "/v1/contracts/$T1/p-new/main/1" "$READER"; [ "$ST" = 404 ] || fail "a freeze with no token was stored (HTTP $ST)"
finish
