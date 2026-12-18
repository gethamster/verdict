#!/bin/sh
# Of two runs racing to judge the same files in the same environment, only
# the one that issues the verdict records anything. Project q: check a
# (sleep 2) and check b (true), one obligation each, frozen first. Two runs
# of it in environment e1 start together, so both find no verdict and run
# their checks; one exits 0 (accept) and the other 2, its output saying
# another run issued the verdict first. Afterwards the store holds, for e1,
# exactly one attempt, two pieces of evidence and one verdict (main: two
# attempts and four pieces of evidence, since the loser recorded its own
# before its verdict was refused). Done twice: (1) both runs on one SQLite
# store (--store sqlite://), and (2) both through the judged server on a
# Postgres 17 store (Docker), with one token allowed every operation.
. "$(dirname "$0")/../../lib/lib.sh"

# race NAME STORE ARGS...: two runs of q in e1 at once with ARGS (where to
# record); checks their exits, output and what STORE holds for e1.
race() {
  rn=$1; rstore=$2; shift 2
  for i in 1 2; do
    python3 -I "$LIB/run.py" --limit 300 --out "$W/$rn-$i.out" --err "$W/$rn-$i.err" \
      --time "$W/$rn-$i.time" -- "$@" &
    eval "rp$i=\$!"
  done
  set +e
  wait "$rp1"; rc1=$?
  wait "$rp2"; rc2=$?
  set -e
  echo "$rn: exits $rc1 and $rc2"
  case "$rc1 $rc2" in
    "0 2") loser=2 ;;
    "2 0") loser=1 ;;
    *) fail "$rn: exits $rc1 and $rc2, want 0 and 2: $(cerr "$rn-1") | $(cerr "$rn-2")"; loser="" ;;
  esac
  if [ -n "$loser" ] && ! grep -q 'another run issued the verdict' "$W/$rn-$loser.out" "$W/$rn-$loser.err"; then
    fail "$rn: the run that exited 2 does not say another run issued the verdict first"
  fi
  got=$(recorded "$rstore" e1)
  echo "$rn: e1: $got"
  [ "$got" = "1 attempts, 2 evidence, 1 verdicts" ] || fail "$rn: the store holds $got for e1, want 1 attempts, 2 evidence, 1 verdicts"
}

Q="$W/q"; { check a 'sleep 2'; check b true; } | contract "$Q" q; commit "$Q"

# (1) SQLite, in this process.
DB="$W/q.db"
cli f1 "$OV" freeze --store "sqlite://$DB" "$Q"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze (sqlite): exit $RC $(cerr f1)"; exit 1; }
race sqlite "$DB" "$OV" run -q --store "sqlite://$DB" --env e1 "$Q"

# (2) The server on Postgres.
pg_up race
T=$(tok)
serve_with srv "$SRV" "$PGURL" OSS_VERDICT_CREDENTIALS="[$(cred c t "$T" "$ALL")]"
cli f2 env OSS_VERDICT_TOKEN="$T" "$OV" freeze --server "$URL" --tenant t "$Q"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze (server): exit $RC $(cerr f2)"; exit 1; }
race postgres "pg:$PG" env OSS_VERDICT_TOKEN="$T" "$OV" run -q --server "$URL" --tenant t --env e1 "$Q"
finish
