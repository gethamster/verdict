#!/bin/sh
# A service too old to record a run in one request stops the run before any
# check runs, saying the service must be upgraded, and nothing is recorded.
# The service is the server of 6a88ad4, the commit before one-request
# recording, built from this repository's history into the scenarios' cache
# (old_build; could not run, exit 127, without that commit), on a fresh
# SQLite store, with one token allowed every operation. Project o: check a,
# which writes a stamp file outside the judged files, and check b (true);
# frozen with the CLI under test. Then `run --env e1` with it exits 3,
# before check a runs (no stamp), with stderr saying to upgrade the service
# (a line holding "upgrade"), and the store holds nothing for e1 (that
# commit's own CLI records and accepts there, exit 0).
. "$(dirname "$0")/../../lib/lib.sh"
old_build 6a88ad4
OLD=$OLDSRV
T=$(tok)
serve_with old "$OLD" "sqlite://$W/old.db" OSS_VERDICT_CREDENTIALS="[$(cred c t "$T" "$ALL")]"
STAMP="$W/a-ran"
O="$W/o"; { check a "touch $STAMP"; check b true; } | contract "$O" o; commit "$O"
cli f env OSS_VERDICT_TOKEN="$T" "$OV" freeze --server "$URL" --tenant t "$O"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }
cli r1 env OSS_VERDICT_TOKEN="$T" "$OV" run --server "$URL" --tenant t --env e1 "$O"
echo "r1: exit $RC; stderr: $(cerr r1)"
[ "$RC" = 3 ] || fail "r1: exit $RC, want 3"
[ ! -e "$STAMP" ] || fail "check a ran; the run should stop before any check runs"
grep -qi upgrade "$W/r1.err" || fail "r1's stderr does not say to upgrade the service"
got=$(recorded "$W/old.db" e1)
echo "e1: $got"
[ "$got" = "0 attempts, 0 evidence, 0 verdicts" ] || fail "the store holds $got for e1, want nothing"
finish
