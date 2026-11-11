#!/bin/sh
# Redoing a verdict needs its own permission, verdict:redo, checked by the
# service as well as before any check runs. The judged server on a fresh
# SQLite store, with two credentials for organization t: G with every
# operation and verdict:redo, A with every operation but verdict:redo.
# Project f: check a appends to a counter file and passes only while a flag
# file exists (both outside the judged files); check b (true). Frozen
# with G.
#  - A `run --env e1` without the flag: exit 1 (reject).
#  - A `run --env e1 --redo "retry"`: exit 3, stderr names verdict:redo,
#    a not run again, e1 still holds one verdict.
#  - The same through the API: POST /v1/runs with A's token and
#    "redo": {"revises": <the verdict's id>, "reason": "api"} is a 403
#    naming verdict:redo, and nothing is stored.
#  - With the flag, G `run --env e1 --redo "flag fixed"`: exit 0; e1 holds
#    two verdicts.
#  - A `run --env e1`: exit 0 (the newest counts), a not run again.
#  - `show --issued-by g` exits 0; `show --issued-by a` exits 2 (the newest
#    was issued by g).
#  - Through the API with G's token: a redo whose "revises" is the first
#    verdict (no longer the newest) is a 409, nothing stored; a run without
#    "redo" for those files is a 409, nothing stored.
. "$(dirname "$0")/../../lib/lib.sh"
G=$(tok); A=$(tok)
serve srv OSS_VERDICT_CREDENTIALS="[$(cred g t "$G" "$ALL,\"verdict:redo\""),$(cred a t "$A" "$ALL")]"
DB="$W/srv.db"
OK="$W/ok"; RUNS_A="$W/a-runs"; : > "$RUNS_A"
F="$W/f"; { check a "echo x >> $RUNS_A; test -e $OK"; check b true; } | contract "$F" f; commit "$F"
aran() { lines "$RUNS_A"; }
ov() { name=$1 tk=$2; shift 2; cli "$name" env OSS_VERDICT_TOKEN="$tk" "$OV" "$@"; }
ov f "$G" freeze --server "$URL" --tenant t "$F"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }
# api NAME TOKEN REVISES: POST /v1/runs for f's files in e1 with TOKEN; with
# REVISES (a verdict id) as a redo, else as a plain run. Status in ST.
api() {
  redo=""
  [ -z "$3" ] || redo=$(printf ',"redo":{"revises":%s,"reason":"api"}' "$3")
  body=$(printf '{"tenant":"t","project":"f","thread":"main","version":1,"artifact_digest":"%s","environment_id":"e1","principal_issuer":"x","principal_subject":"x","attempt":{"id":"%s-%s"},"artifact_kind":"manifest","evidence":[{"obligation_id":"a","procedure_id":"a","observation":{"result":"pass","exit_code":0,"duration_ms":1},"collection_status":"complete","artifact_match":true},{"obligation_id":"b","procedure_id":"b","observation":{"result":"pass","exit_code":0,"duration_ms":1},"collection_status":"complete","artifact_match":true}],"runner_id":"api"%s}' "$DIG" "$1" "$R" "$redo")
  ST=$(curl -s -o "$W/$1.json" -w '%{http_code}' -X POST -H "Authorization: Bearer $2" \
    -H 'Content-Type: application/json' -H "Idempotency-Key: $1-$R" --data "$body" "$URL/v1/runs")
}

ov r1 "$A" run -q --server "$URL" --tenant t --env e1 "$F"; want r1 1
ov s1 "$A" show --server "$URL" --tenant t --env e1 --format json "$F"
V1=$(field "$W/s1.out" id); DIG=$(field "$W/s1.out" artifact_digest)
echo "r1: verdict $V1 for $DIG"

ov d0 "$A" run -q --server "$URL" --tenant t --env e1 --redo "retry" "$F"; want d0 3
grep -q 'verdict:redo' "$W/d0.err" || fail "A's redo: stderr does not name verdict:redo"
[ "$(aran)" = 1 ] || fail "A's redo ran a"
[ "$(count "$DB" verdicts e1)" = 1 ] || fail "after A's redo, e1 holds $(count "$DB" verdicts e1) verdicts, want 1"
api apiA "$A" "$V1"
echo "API redo with A: $ST"
[ "$ST" = 403 ] || fail "API redo with A: $ST, want 403 $(head -c 300 "$W/apiA.json")"
grep -q 'verdict:redo' "$W/apiA.json" || fail "API redo with A: the 403 does not name verdict:redo"
[ "$(count "$DB" verdicts e1)" = 1 ] || fail "after the API redo with A, e1 holds $(count "$DB" verdicts e1) verdicts, want 1"
[ "$(count "$DB" attempts e1)" = 1 ] || fail "after the API redo with A, e1 holds $(count "$DB" attempts e1) attempts, want 1"

touch "$OK"
ov d1 "$G" run -q --server "$URL" --tenant t --env e1 --redo "flag fixed" "$F"; want d1 0
[ "$(count "$DB" verdicts e1)" = 2 ] || fail "after G's redo, e1 holds $(count "$DB" verdicts e1) verdicts, want 2"
n=$(aran)
ov r2 "$A" run -q --server "$URL" --tenant t --env e1 "$F"; want r2 0
[ "$(aran)" = "$n" ] || fail "r2 ran a again"
ov sg "$A" show --server "$URL" --tenant t --env e1 --issued-by g "$F"; want sg 0
ov sa "$A" show --server "$URL" --tenant t --env e1 --issued-by a "$F"; want sa 2

api stale "$G" "$V1"
echo "API redo of the superseded verdict: $ST"
[ "$ST" = 409 ] || fail "API redo of the superseded verdict: $ST, want 409 $(head -c 300 "$W/stale.json")"
api plain "$G" ""
echo "API run without redo: $ST"
[ "$ST" = 409 ] || fail "API run without redo of judged files: $ST, want 409 $(head -c 300 "$W/plain.json")"
got=$(recorded "$DB" e1); echo "e1: $got"
[ "$got" = "2 attempts, 4 evidence, 2 verdicts" ] || fail "e1 holds $got, want 2 attempts, 4 evidence, 2 verdicts"
finish
