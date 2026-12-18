#!/bin/sh
# A token needs the same operations to record a run as before, and one that
# lacks them, or is bound to other environments, is refused before any
# check runs, with nothing recorded. The judged server on a fresh SQLite
# store, with three credentials for organization t: F with every operation,
# N with every one but verdict:issue, and E with every operation but bound
# to environment e1. Project k: check a, which writes a stamp file outside
# the judged files, and check b (true); frozen with F.
#  - N, `run --env e1`: exit 3, stderr names `verdict:issue`, check a never
#    ran, nothing recorded for e1.
#  - E, `run --env e2`: exit 3, check a never ran, nothing recorded for e2.
#  - E, `run --env e1`: exit 0 (accept); for e1 the store holds one attempt,
#    two pieces of evidence and one verdict.
. "$(dirname "$0")/../../lib/lib.sh"
F=$(tok); N=$(tok); E=$(tok)
NOVERDICT='"read","contract:freeze","attempt:write","evidence:write","outcome:write"'
ecred=$(printf '{"caller_id":"e","tenant_id":"t","token_sha256":"%s","allowed_operations":[%s],"environments":["e1"]}' "$(sha "$E")" "$ALL")
serve srv OSS_VERDICT_CREDENTIALS="[$(cred f t "$F" "$ALL"),$(cred n t "$N" "$NOVERDICT"),$ecred]"
DB="$W/srv.db"
STAMP="$W/a-ran"
K="$W/k"; { check a "touch $STAMP"; check b true; } | contract "$K" k; commit "$K"
cli f env OSS_VERDICT_TOKEN="$F" "$OV" freeze --server "$URL" --tenant t "$K"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }

cli n1 env OSS_VERDICT_TOKEN="$N" "$OV" run -q --server "$URL" --tenant t --env e1 "$K"
echo "N e1: exit $RC; $(cerr n1)"
[ "$RC" = 3 ] || fail "N e1: exit $RC, want 3"
grep -q 'verdict:issue' "$W/n1.err" || fail "N e1: stderr does not name verdict:issue"
[ ! -e "$STAMP" ] || { fail "N e1: check a ran"; rm "$STAMP"; }
got=$(recorded "$DB" e1); [ "$got" = "0 attempts, 0 evidence, 0 verdicts" ] || fail "N e1: the store holds $got for e1, want nothing"

cli e2 env OSS_VERDICT_TOKEN="$E" "$OV" run -q --server "$URL" --tenant t --env e2 "$K"
echo "E e2: exit $RC; $(cerr e2)"
[ "$RC" = 3 ] || fail "E e2: exit $RC, want 3"
[ ! -e "$STAMP" ] || { fail "E e2: check a ran"; rm "$STAMP"; }
got=$(recorded "$DB" e2); [ "$got" = "0 attempts, 0 evidence, 0 verdicts" ] || fail "E e2: the store holds $got for e2, want nothing"

cli e1 env OSS_VERDICT_TOKEN="$E" "$OV" run -q --server "$URL" --tenant t --env e1 "$K"
echo "E e1: exit $RC"
[ "$RC" = 0 ] || fail "E e1: exit $RC, want 0 $(cerr e1)"
got=$(recorded "$DB" e1); echo "e1: $got"
[ "$got" = "1 attempts, 2 evidence, 1 verdicts" ] || fail "E e1: the store holds $got for e1, want 1 attempts, 2 evidence, 1 verdicts"
finish
