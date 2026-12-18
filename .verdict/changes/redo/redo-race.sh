#!/bin/sh
# Of two redos of the same verdict racing, only one records. Project q:
# check a waits 2 s and passes only while a flag file exists (outside the
# judged files); check b (true). Frozen first. `run --env e1` without the
# flag rejects (one verdict). Then, with the flag, two
# `run --env e1 --redo "race"` start together: one exits 0, the other 2
# with its output saying another run (it holds "another run"), and e1
# holds exactly two verdicts and two attempts. Done twice: (1) both on one
# SQLite store (--store sqlite://), and (2) both through the judged server
# on a Postgres 17 store (Docker), with one token allowed every operation
# and verdict:redo.
. "$(dirname "$0")/../../lib/lib.sh"
OK="$W/ok"
Q="$W/q"; { check a "sleep 2; test -e $OK"; check b true; } | contract "$Q" q; commit "$Q"

# race NAME STORE ARGS...: first `ARGS run --env e1` (a reject), then two
# redos with ARGS at once; checks exits, output and what STORE holds for e1.
race() {
  rn=$1; rstore=$2; shift 2
  rm -f "$OK"
  cli "$rn-first" "$@" --env e1
  [ "$RC" = 1 ] || { echo "FAIL: setup: $rn: the first run exited $RC, want 1 $(cerr "$rn-first")"; exit 1; }
  touch "$OK"
  for i in 1 2; do
    python3 -I "$LIB/run.py" --limit 300 --out "$W/$rn-$i.out" --err "$W/$rn-$i.err" \
      --time "$W/$rn-$i.time" -- "$@" --env e1 --redo race &
    eval "rp$i=\$!"
  done
  set +e
  wait "$rp1"; rc1=$?
  wait "$rp2"; rc2=$?
  set -e
  echo "$rn: redos exit $rc1 and $rc2"
  case "$rc1 $rc2" in
    "0 2") loser=2 ;;
    "2 0") loser=1 ;;
    *) fail "$rn: redos exit $rc1 and $rc2, want 0 and 2: $(cerr "$rn-1") | $(cerr "$rn-2")"; loser="" ;;
  esac
  if [ -n "$loser" ] && ! grep -q 'another run' "$W/$rn-$loser.out" "$W/$rn-$loser.err"; then
    fail "$rn: the redo that exited 2 does not say another run went first"
  fi
  got=$(recorded "$rstore" e1)
  echo "$rn: e1: $got"
  [ "$got" = "2 attempts, 4 evidence, 2 verdicts" ] || fail "$rn: the store holds $got for e1, want 2 attempts, 4 evidence, 2 verdicts"
}

# (1) SQLite, in this process. The project path is given before the
# options race() adds, which the CLI accepts.
DB="$W/q.db"
cli f1 "$OV" freeze --store "sqlite://$DB" "$Q"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze (sqlite): exit $RC $(cerr f1)"; exit 1; }
race sqlite "$DB" "$OV" run -q --store "sqlite://$DB" "$Q"

# (2) The server on Postgres.
pg_up race
T=$(tok)
serve_with srv "$SRV" "$PGURL" OSS_VERDICT_CREDENTIALS="[$(cred c t "$T" "$ALL,\"verdict:redo\"")]"
cli f2 env OSS_VERDICT_TOKEN="$T" "$OV" freeze --server "$URL" --tenant t "$Q"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze (server): exit $RC $(cerr f2)"; exit 1; }
race postgres "pg:$PG" env OSS_VERDICT_TOKEN="$T" "$OV" run -q --server "$URL" --tenant t "$Q"
finish
