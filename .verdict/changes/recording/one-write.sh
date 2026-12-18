#!/bin/sh
# A run records with one write request. The judged server, on a fresh SQLite
# store, with one token allowed every operation; the CLI reaches it through
# proxy.py, which logs every request. Project p: checks a and b (true), one
# obligation each, frozen first. Then `run --env e1`: exits 0 (accept); the
# proxy saw exactly one POST while it ran (main: an attempt, one evidence
# per obligation and the verdict, four in all); the store holds, for e1, one
# attempt, two pieces of evidence and one verdict; and the verdict cites
# exactly the two pieces of evidence stored for e1. A second run of the same
# files in e1 sends no POST (they are already judged).
. "$(dirname "$0")/../../lib/lib.sh"
T=$(tok)
serve srv OSS_VERDICT_CREDENTIALS="[$(cred c t "$T" "$ALL")]"
DB="$W/srv.db"
proxy px "$URL"
P="$W/p"; { check a true; check b true; } | contract "$P"; commit "$P"
cli f env OSS_VERDICT_TOKEN="$T" "$OV" freeze --server "$PURL" --tenant t "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }

from=$(lines "$PLOG")
cli r1 env OSS_VERDICT_TOKEN="$T" "$OV" run -q --server "$PURL" --tenant t --env e1 "$P"
echo "r1: exit $RC; requests:"; requests "$PLOG" "$from" | sed 's/^/  /'
[ "$RC" = 0 ] || fail "r1: exit $RC, want 0 $(cerr r1)"
posts=$(requests "$PLOG" "$from" POST | wc -l | tr -d ' ')
[ "$posts" = 1 ] || fail "r1 sent $posts POST requests, want 1"
got=$(recorded "$DB" e1)
echo "e1: $got"
[ "$got" = "1 attempts, 2 evidence, 1 verdicts" ] || fail "the store holds $got for e1, want 1 attempts, 2 evidence, 1 verdicts"
cli s1 env OSS_VERDICT_TOKEN="$T" "$OV" show --server "$URL" --tenant t --env e1 --format json "$P"
[ "$RC" = 0 ] || fail "show e1: exit $RC $(cerr s1)"
cites=$(python3 -I -c 'import json, sqlite3, sys
v = json.load(open(sys.argv[1]))
v = v.get("record", v)
cited = sorted(i for o in v["verdict"]["obligations"] if isinstance(o, dict) for i in o["evidence_ids"]) if "verdict" in v else sorted(i for o in v["obligations"] for i in o["evidence_ids"])
db = sqlite3.connect(sys.argv[2])
mine = sorted(i for (i,) in db.execute("select id from evidence where environment_id = ?", ("e1",)))
print("same" if cited == mine else "cited %s, stored for e1 %s" % (cited, mine))' "$W/s1.out" "$DB" 2>&1)
[ "$cites" = same ] || fail "the verdict's evidence: $cites"

from=$(lines "$PLOG")
cli r2 env OSS_VERDICT_TOKEN="$T" "$OV" run -q --server "$PURL" --tenant t --env e1 "$P"
[ "$RC" = 0 ] || fail "r2: exit $RC, want 0 $(cerr r2)"
posts=$(requests "$PLOG" "$from" POST | wc -l | tr -d ' ')
[ "$posts" = 0 ] || fail "r2 (already judged) sent $posts POST requests, want 0"
finish
