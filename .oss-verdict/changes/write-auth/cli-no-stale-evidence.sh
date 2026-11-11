#!/bin/sh
# A run refused for lacking verdict:issue records nothing: after it (with the
# check failing), the check is made to pass without changing the files, and
# a run with the full token accepts. Stale failing evidence would make it
# reject.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
P="$W/p"; mkproj "$P" "sh $W/gated.sh"
tcli "$ADMIN" freeze freeze --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || { echo "FAIL: setup: freeze: $(cerr freeze)"; exit 1; }
tcli "$NOVERDICT" first run --server "$URL" --tenant "$T1" --env "$ENVID" -q "$P"
echo "run without verdict:issue, check failing: exit $RC $(cerr first)"
[ "$RC" = 3 ] || fail "the run without verdict:issue: exit $RC, want 3"
touch "$GATE"
tcli "$ADMIN" second run --server "$URL" --tenant "$T1" --env "$ENVID" -q "$P"
echo "run with the full token, check passing: exit $RC"
[ "$RC" = 0 ] && grep -q ACCEPT "$W/second.out" || fail "the full run did not accept (exit $RC): $(grep -m1 '^## ' "$W/second.out") $(cerr second)"
finish
