#!/bin/sh
# With $OSS_VERDICT_TOKEN set, freeze, run and show work end to end against a
# server that authenticates: freeze exits 0, run accepts (0), show and show
# --commit HEAD find the verdict (0), with --server or $OSS_VERDICT_SERVER,
# and the records are on the server.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
authenticates
P="$W/p"; mkproj "$P" "true"
tcli "$ADMIN" freeze freeze --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || fail "freeze with the token: exit $RC $(cerr freeze)"
tcli "$ADMIN" run run --server "$URL" --tenant "$T1" --env "$ENVID" "$P"; [ "$RC" = 0 ] || fail "run with the token: exit $RC, want 0 (accept) $(cerr run)"
grep -q ACCEPT "$W/run.out" || fail "run did not print an accept: $(head -c 300 "$W/run.out")"
tcli "$ADMIN" show show --server "$URL" --tenant "$T1" --env "$ENVID" "$P"; [ "$RC" = 0 ] || fail "show with the token: exit $RC $(cerr show)"
tcli "$ADMIN" show-commit show --server "$URL" --tenant "$T1" --env "$ENVID" --commit HEAD "$P"; [ "$RC" = 0 ] || fail "show --commit HEAD with the token: exit $RC $(cerr show-commit)"
set +e; env OSS_VERDICT_SERVER="$URL" OSS_VERDICT_TOKEN="$READER" "$OV" show --tenant "$T1" --env "$ENVID" "$P" >"$W/show-env.out" 2>"$W/show-env.err"; RC=$?; set -e
[ "$RC" = 0 ] || fail "show with \$OSS_VERDICT_SERVER and the read token: exit $RC $(cerr show-env)"
req GET "/v1/contracts/$T1/p/main/1" "$READER"; wantst 200 "the frozen contract on the server"
finish
