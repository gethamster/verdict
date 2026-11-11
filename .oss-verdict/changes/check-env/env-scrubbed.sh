#!/bin/sh
# Checks see no OSS_VERDICT_* variable, while the run itself still uses them.
# (1) Local store from the environment: the project has two checks, each
# writing its whole environment as JSON outside the judged files. The run
# gets OSS_VERDICT_STORE (SQLite), _TENANT, _ENV, _TRACE_THREAD, _JOBS=2,
# _ISSUED_BY, _TOKEN, _CLICKHOUSE_URL (with a password) and a made-up
# OSS_VERDICT_MADE_UP, beside KEEP_ME, PGPASSWORD, DATABASE_URL,
# XOSS_VERDICT_STORE and OSS_VERDICTX. Neither check's environment has a name
# starting with OSS_VERDICT_, or any value holding the token, the made-up
# value, the ClickHouse password, the tenant, the environment id, the trace
# thread or the issuer; the five others are there with their values. The run
# accepts, and the store named by OSS_VERDICT_STORE holds its verdict, under
# that tenant and environment id, with an attempt on that trace thread.
# (2) Server: against the judged oss-verdict-server with credentials, the run
# gets OSS_VERDICT_SERVER, _TOKEN, _TENANT and _ENV. The check's environment
# has no OSS_VERDICT_ name and no value holding the token or the server's
# address; the run accepts and `show` (same settings) finds the accept.
. "$(dirname "$0")/../../lib/lib.sh"

# envcheck NAME FILE...: the dumped environments in FILE... have no
# OSS_VERDICT_ name, no value holding a $SECRETS word, and every $KEEP
# NAME=VALUE pair.
envcheck() {
  ename=$1; shift
  python3 -I - "$ename" "$SECRETS" "$KEEP" "$@" <<'PY' || FAILED=1
import json, sys
name, secrets, keep, files = sys.argv[1], sys.argv[2].split(), sys.argv[3].split(), sys.argv[4:]
bad = []
for f in files:
    try:
        env = json.load(open(f))
    except Exception as e:  # noqa: BLE001
        bad.append(f"{name}: the check did not write its environment ({f}: {e!r})")
        continue
    ours = sorted(k for k in env if k.startswith("OSS_VERDICT_"))
    print(f"{name}: {f.rsplit('/', 1)[-1]}: OSS_VERDICT_ names: {ours or 'none'}")
    if ours:
        bad.append(f"{name}: the check's environment has {ours}")
    for s in secrets:
        hits = sorted(k for k, v in env.items() if s in v)
        if hits:
            bad.append(f"{name}: a value holds {s!r}: {hits}")
    for pair in keep:
        k, _, v = pair.partition("=")
        if env.get(k) != v:
            bad.append(f"{name}: {k} is {env.get(k)!r}, want {v!r} (kept as given)")
for b in bad:
    print("FAIL: " + b)
sys.exit(1 if bad else 0)
PY
}

# (1) A local store from the environment.
P1="$W/p1"
{ check a "python3 -I $DUMP $W/env1-a.json"; check b "python3 -I $DUMP $W/env1-b.json"; } | contract "$P1"
commit "$P1"
STORE1="$W/s1.db"
cli freeze1 env OSS_VERDICT_STORE="sqlite://$STORE1" OSS_VERDICT_TENANT="tenant-$R" "$OV" freeze "$P1"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr freeze1)"; exit 1; }
cli run1 env OSS_VERDICT_STORE="sqlite://$STORE1" OSS_VERDICT_TENANT="tenant-$R" OSS_VERDICT_ENV="env-$R" \
  OSS_VERDICT_TRACE_THREAD="thread-$R" OSS_VERDICT_JOBS=2 OSS_VERDICT_ISSUED_BY="issuer-$R" \
  OSS_VERDICT_TOKEN="tok-$R" OSS_VERDICT_CLICKHOUSE_URL="http://u:chpw-$R@127.0.0.1:1" \
  OSS_VERDICT_MADE_UP="made-$R" KEEP_ME="keep-$R" PGPASSWORD="pg-$R" DATABASE_URL="db-$R" \
  XOSS_VERDICT_STORE="x-$R" OSS_VERDICTX="y-$R" "$OV" run -q "$P1"
echo "(1) run: exit $RC"
[ "$RC" = 0 ] || fail "(1) run: exit $RC, want 0 (accept) $(cerr run1)"
SECRETS="tok-$R made-$R chpw-$R tenant-$R env-$R thread-$R issuer-$R s1.db"
KEEP="KEEP_ME=keep-$R PGPASSWORD=pg-$R DATABASE_URL=db-$R XOSS_VERDICT_STORE=x-$R OSS_VERDICTX=y-$R"
envcheck "(1)" "$W/env1-a.json" "$W/env1-b.json"
got=$(python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
v = db.execute("select decision, tenant_id, environment_id from verdicts").fetchall()
a = db.execute("select thread_id from attempts").fetchall()
print("verdicts %s attempts %s" % (v, a))' "$STORE1" 2>&1)
echo "(1) store: $got"
[ "$got" = "verdicts [('accept', 'tenant-$R', 'env-$R')] attempts [('thread-$R',)]" ] \
  || fail "(1) the store named by OSS_VERDICT_STORE does not hold one accept under tenant-$R and env-$R with an attempt on thread-$R: $got"

# (2) A server, with a token.
TEN="t-$R"; ADMIN=$(tok)
serve api OSS_VERDICT_CREDENTIALS="[$(cred "admin-$R" "$TEN" "$ADMIN" "$ALL")]"
P2="$W/p2"
check c "python3 -I $DUMP $W/env2.json" | contract "$P2"
commit "$P2"
cli freeze2 env OSS_VERDICT_SERVER="$URL" OSS_VERDICT_TOKEN="$ADMIN" OSS_VERDICT_TENANT="$TEN" "$OV" freeze "$P2"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze on the server: exit $RC $(cerr freeze2)"; exit 1; }
cli run2 env OSS_VERDICT_SERVER="$URL" OSS_VERDICT_TOKEN="$ADMIN" OSS_VERDICT_TENANT="$TEN" \
  OSS_VERDICT_ENV="senv-$R" "$OV" run -q "$P2"
echo "(2) run: exit $RC"
[ "$RC" = 0 ] || fail "(2) run against the server: exit $RC, want 0 (accept) $(cerr run2)"
SECRETS="$ADMIN 127.0.0.1:$PORT senv-$R"
KEEP=""
envcheck "(2)" "$W/env2.json"
cli show2 env OSS_VERDICT_SERVER="$URL" OSS_VERDICT_TOKEN="$ADMIN" OSS_VERDICT_TENANT="$TEN" \
  OSS_VERDICT_ENV="senv-$R" "$OV" show --format json "$P2"
dec=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["decision"])' "$W/show2.out" 2>/dev/null || echo none)
echo "(2) show: exit $RC, decision $dec"
[ "$RC" = 0 ] && [ "$dec" = accept ] || fail "(2) show on the server: exit $RC, decision $dec, want 0 and accept $(cerr show2)"
finish
