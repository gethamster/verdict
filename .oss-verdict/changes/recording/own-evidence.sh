#!/bin/sh
# A run's verdict weighs only the evidence that run recorded, and the
# service's separate write routes still work as before. Through the judged
# server, with one token allowed every operation, on a SQLite store and
# then on a Postgres 17 store (Docker). Project r: checks a and b (true),
# one obligation each, frozen first.
#  - `run --env probe` accepts; `show --format json` gives the files' digest
#    and the contract's id.
#  - What an aborted run leaves behind, posted with curl through the
#    separate routes: an attempt in environment e2 for those files, and a
#    piece of evidence for obligation a from check a with result fail.
#    Each is stored (2xx).
#  - `run --env e2` exits 0 (accept), and its verdict cites, for each
#    obligation, exactly one piece of evidence, never the posted fail
#    (main: the fail is weighed too, so the run rejects). The posted fail is
#    still stored, and listed for the files.
#  - In environment e3, an attempt, a pass for a and a pass for b posted
#    through the separate routes, then a verdict asked for with
#    POST /v1/verdicts: it is issued (2xx), accepts and cites the two posted
#    passes.
. "$(dirname "$0")/../../lib/lib.sh"
T=$(tok)
AUTH="Authorization: Bearer $T"

# post NAME PATH JSON: POST JSON to the server; the reply in $W/NAME.json,
# its status in ST.
post() {
  ST=$(curl -s -o "$W/$1.json" -w '%{http_code}' -X POST -H "$AUTH" -H 'Content-Type: application/json' \
    -H "Idempotency-Key: $1-$R" --data "$3" "$URL$2")
}
# cited FILE: "obligation:ids;..." for the verdict JSON in FILE.
cited() {
  python3 -I -c 'import json, sys
def find(v):
    if isinstance(v, dict):
        if isinstance(v.get("obligations"), list) and all(isinstance(o, dict) and "evidence_ids" in o for o in v["obligations"]):
            return v["obligations"]
        v = list(v.values())
    if isinstance(v, list):
        for x in v:
            r = find(x)
            if r is not None:
                return r
print(";".join("%s:%s" % (o["obligation_id"], ",".join(map(str, sorted(o["evidence_ids"])))) for o in sorted(find(json.load(open(sys.argv[1]))), key=lambda o: o["obligation_id"])))' "$1"
}
attempt() {
  printf '{"id":"%s","thread_id":"main","contract_id":%s,"tenant_id":"t","project_id":"r","principal_issuer":"x","principal_subject":"x","environment_id":"%s","input_artifact_digest":"%s"}' \
    "$1" "$CID" "$2" "$DIG"
}
evidence() {
  printf '{"contract_id":%s,"obligation_id":"%s","attempt_id":"%s","artifact_digest":"%s","environment_id":"%s","procedure_id":"%s","procedure_version":"1","producer_identity":"oss-verdict","tenant_id":"t","principal_issuer":"x","principal_subject":"x","observation":{"result":"%s","exit_code":%s,"duration_ms":5},"collection_status":"complete","artifact_match":true,"artifact_kind":"manifest"}' \
    "$CID" "$1" "$2" "$DIG" "$3" "$1" "$4" "$5"
}

# case NAME STORE_URL COUNT_STORE
case_() {
  cn=$1
  serve_with "$cn" "$SRV" "$2" OSS_VERDICT_CREDENTIALS="[$(cred c t "$T" "$ALL")]"
  P="$W/$cn-r"; { check a true; check b true; } | contract "$P" r; commit "$P"
  cli "$cn-f" env OSS_VERDICT_TOKEN="$T" "$OV" freeze --server "$URL" --tenant t "$P"
  [ "$RC" = 0 ] || { echo "FAIL: setup: $cn: freeze: exit $RC $(cerr "$cn-f")"; exit 1; }
  cli "$cn-probe" env OSS_VERDICT_TOKEN="$T" "$OV" run -q --server "$URL" --tenant t --env probe "$P"
  [ "$RC" = 0 ] || { echo "FAIL: setup: $cn: run probe: exit $RC $(cerr "$cn-probe")"; exit 1; }
  cli "$cn-show" env OSS_VERDICT_TOKEN="$T" "$OV" show --server "$URL" --tenant t --env probe --format json "$P"
  [ "$RC" = 0 ] || { echo "FAIL: setup: $cn: show probe: exit $RC $(cerr "$cn-show")"; exit 1; }
  DIG=$(field "$W/$cn-show.out" artifact_digest)
  CID=$(field "$W/$cn-show.out" contract_id)
  echo "$cn: files $DIG, contract $CID"

  post "$cn-oa" /v1/attempts "$(attempt "aborted-$cn-$R" e2)"
  [ "${ST#2}" != "$ST" ] || { echo "FAIL: setup: $cn: posting the attempt: $ST $(head -c 400 "$W/$cn-oa.json")"; exit 1; }
  post "$cn-oe" /v1/evidence "$(evidence a "aborted-$cn-$R" e2 fail 1)"
  [ "${ST#2}" != "$ST" ] || { echo "FAIL: setup: $cn: posting the fail: $ST $(head -c 400 "$W/$cn-oe.json")"; exit 1; }
  ORPHAN=$(field "$W/$cn-oe.json" id)
  echo "$cn: the aborted run's fail is evidence $ORPHAN"

  cli "$cn-e2" env OSS_VERDICT_TOKEN="$T" "$OV" run -q --server "$URL" --tenant t --env e2 "$P"
  echo "$cn: run e2: exit $RC"
  [ "$RC" = 0 ] || fail "$cn: run e2: exit $RC, want 0 (accept): $(head -c 600 "$W/$cn-e2.out" | tr '\n' ' ') $(cerr "$cn-e2")"
  cli "$cn-s2" env OSS_VERDICT_TOKEN="$T" "$OV" show --server "$URL" --tenant t --env e2 --format json "$P"
  if [ "$RC" = 0 ]; then
    c=$(cited "$W/$cn-s2.out")
    echo "$cn: e2 cites $c"
    python3 -I -c 'import sys
rows = dict(r.split(":") for r in sys.argv[1].split(";"))
ok = sorted(rows) == ["a", "b"] and all(v and "," not in v and v != sys.argv[2] for v in rows.values())
sys.exit(0 if ok else 1)' "$c" "$ORPHAN" || fail "$cn: e2's verdict cites $c, want one piece of evidence per obligation and never $ORPHAN"
  else
    fail "$cn: show e2: exit $RC $(cerr "$cn-s2")"
  fi
  ST=$(curl -s -o "$W/$cn-list.json" -w '%{http_code}' -H "$AUTH" "$URL/v1/evidence?tenant=t&contract=$CID&artifact=$DIG")
  python3 -I -c 'import json, sys
sys.exit(0 if any(e.get("id") == int(sys.argv[2]) for e in json.load(open(sys.argv[1]))) else 1)' "$W/$cn-list.json" "$ORPHAN" \
    || fail "$cn: the aborted run's evidence $ORPHAN is no longer listed for the files ($ST)"

  # The separate routes, as an API caller uses them.
  post "$cn-ta" /v1/attempts "$(attempt "api-$cn-$R" e3)"
  [ "${ST#2}" != "$ST" ] || fail "$cn: POST /v1/attempts: $ST $(head -c 400 "$W/$cn-ta.json")"
  post "$cn-ea" /v1/evidence "$(evidence a "api-$cn-$R" e3 pass 0)"
  [ "${ST#2}" != "$ST" ] || fail "$cn: POST /v1/evidence (a): $ST $(head -c 400 "$W/$cn-ea.json")"
  ea=$(field "$W/$cn-ea.json" id)
  post "$cn-eb" /v1/evidence "$(evidence b "api-$cn-$R" e3 pass 0)"
  [ "${ST#2}" != "$ST" ] || fail "$cn: POST /v1/evidence (b): $ST $(head -c 400 "$W/$cn-eb.json")"
  eb=$(field "$W/$cn-eb.json" id)
  post "$cn-v3" /v1/verdicts "$(printf '{"tenant":"t","project":"r","thread":"main","version":1,"artifact_digest":"%s","environment_id":"e3","runner_id":"api","principal_issuer":"x","principal_subject":"x"}' "$DIG")"
  if [ "${ST#2}" = "$ST" ]; then
    fail "$cn: POST /v1/verdicts: $ST $(head -c 400 "$W/$cn-v3.json")"
  else
    d=$(field "$W/$cn-v3.json" decision); c=$(cited "$W/$cn-v3.json")
    echo "$cn: e3 through the separate routes: $d, cites $c"
    [ "$d" = accept ] || fail "$cn: the verdict asked for through POST /v1/verdicts is $d, want accept"
    [ "$c" = "a:$ea;b:$eb" ] || fail "$cn: that verdict cites $c, want a:$ea;b:$eb"
  fi
}

case_ sqlite "sqlite://$W/srv.db"
pg_up own
case_ postgres "$PGURL"
finish
