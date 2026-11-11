#!/bin/sh
# A run whose reply is lost still reports its own verdict. The judged
# server, on a fresh SQLite store, with one token allowed every operation;
# the CLI reaches it through drop-proxy.py, which passes the first POST
# /v1/runs to the server and then closes the connection without sending the
# reply back. Project p: checks a and b (each appends a line to a file
# outside the judged files), frozen first. Then `run --env e1` through the
# proxy:
#  - exits 0 (accept), and its stdout holds the verdict (the word ACCEPT);
#  - its stderr does not say another run issued the verdict;
#  - each check ran exactly once;
#  - the store holds, for e1, one attempt, two pieces of evidence and one
#    verdict: the first request was stored and nothing was stored twice;
#  - the proxy dropped exactly one reply.
# A run that did lose to another run still says so (race.sh, unchanged).
. "$(dirname "$0")/../../lib/lib.sh"
T=$(tok)
serve srv OSS_VERDICT_CREDENTIALS="[$(cred c t "$T" "$ALL")]"
DB="$W/srv.db"
PLOG="$W/px.jsonl"; pport="$W/px.port"
python3 -I "$(dirname "$0")/drop-proxy.py" --upstream "$URL" --log "$PLOG" --port-file "$pport" >"$W/px.out" 2>&1 &
SPIDS="$SPIDS $!"
i=0
while [ $i -lt 100 ] && [ ! -s "$pport" ]; do sleep 0.1; i=$((i + 1)); done
[ -s "$pport" ] || { echo "FAIL: setup: the proxy did not start: $(cat "$W/px.out")"; exit 1; }
PURL="http://127.0.0.1:$(cat "$pport")"; : >> "$PLOG"

N="$W/ran"; : > "$N"
P="$W/p"; { check a "echo a >> $N"; check b "echo b >> $N"; } | contract "$P"; commit "$P"
cli f env OSS_VERDICT_TOKEN="$T" "$OV" freeze --server "$URL" --tenant t "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }

cli r1 env OSS_VERDICT_TOKEN="$T" "$OV" run -q --server "$PURL" --tenant t --env e1 "$P"
echo "r1: exit $RC; proxy log:"; sed 's/^/  /' "$PLOG"
[ "$RC" = 0 ] || fail "r1: exit $RC, want 0 $(cerr r1)"
grep -qi 'accept' "$W/r1.out" || fail "r1: stdout does not hold the verdict: $(head -c 200 "$W/r1.out")"
if grep -qi 'another run' "$W/r1.err"; then fail "r1 says another run issued its own verdict: $(cerr r1)"; fi
[ "$(lines "$N")" = 2 ] || fail "the checks ran $(lines "$N") times in all, want 2"
got=$(recorded "$DB" e1)
echo "e1: $got"
[ "$got" = "1 attempts, 2 evidence, 1 verdicts" ] || fail "the store holds $got for e1, want 1 attempts, 2 evidence, 1 verdicts"
drops=$(grep -c '"dropped": true' "$PLOG" || true)
[ "$drops" = 1 ] || fail "the proxy dropped $drops replies, want 1"
finish
