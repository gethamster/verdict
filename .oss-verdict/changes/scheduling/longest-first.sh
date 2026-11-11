#!/bin/sh
# Under a contract with `parallel = true`, the checks start longest first, by
# how long each took when last recorded for this contract in the store (any
# environment); checks with no recorded time start first, in contract order;
# checks that took as long keep contract order. Without `parallel = true`
# they start in contract order. Evidence stays in contract order. Each run
# below is its own environment id on the same files, SQLite store; checks log
# their start and end.
# (1) Project p, parallel = true: a, b, c of 1 s and d of 3 s, in that order.
#     p1 (--jobs 2, no history): starts a and b first (contract order) and
#     takes about 4 s. p2 (--jobs 2, history from p1): takes under 3.6 s and
#     at least 0.4 s less than p1, since d starts at once. p3 (--jobs 1):
#     starts d, a, b, c. Each accepts, and in p2 the evidence (by id) is in
#     contract order.
# (2) Project q, without parallel, the same checks: q1 then q2 (--jobs 2,
#     history from q1) both start a, b, c, d.
# (3) Project p with --store memory (no history): starts a, b, c, d (--jobs 1).
# (4) Project r, parallel = true: a fails after 0.5 s (mandatory), b and c of
#     1 s, d of 3 s. r1 (--jobs 2 --fail-fast) records only a (b is stopped,
#     c and d never start). r2 (--jobs 1): starts b, c, d (no history, in
#     contract order) and then a.
. "$(dirname "$0")/../../lib/lib.sh"
STORE="$W/s.db"
L="$W/stamps"
four() {
  check a "$(stamped a 1 "$L")"; check b "$(stamped b 1 "$L")"
  check c "$(stamped c 1 "$L")"; check d "$(stamped d 3 "$L")"
}
P="$W/p"; four | contract "$P" p 'parallel = true'; commit "$P"
Q="$W/q"; four | contract "$Q" q; commit "$Q"
R="$W/r"
{ check a "sh $LIB/stamp.sh a 0.5 $L; exit 1"; check b "$(stamped b 1 "$L")"
  check c "$(stamped c 1 "$L")"; check d "$(stamped d 3 "$L")"; } | contract "$R" r 'parallel = true'
commit "$R"
for d in "$P" "$Q" "$R"; do
  cli f "$OV" freeze --store "sqlite://$STORE" "$d"
  [ "$RC" = 0 ] || { echo "FAIL: setup: freeze $d: exit $RC $(cerr f)"; exit 1; }
done
# order NAME WANT_RC WANT_ORDER: the run NAME just made exited WANT_RC and its
# checks started in WANT_ORDER ("-" for any); its stamps move to NAME.stamps.
order() {
  oname=$1 owant=$2 oorder=$3
  got=$(starts "$L")
  mv "$L" "$W/$oname.stamps" 2>/dev/null || true
  echo "$oname: exit $RC in ${SECS}s; started $got"
  [ "$RC" = "$owant" ] || fail "$oname: exit $RC, want $owant $(cerr "$oname")"
  [ "$oorder" = - ] || [ "$got" = "$oorder" ] || fail "$oname: started $got, want $oorder"
}
run() { rname=$1; shift; cli "$rname" --lock "$OV" run -q "$@"; }

# (1)
run p1 --store "sqlite://$STORE" --env p1 --jobs 2 "$P"; order p1 0 -; p1s=$SECS
case "$got" in a,b,*|b,a,*) ;; *) fail "p1 started $got, want a and b first (contract order)" ;; esac
run p2 --store "sqlite://$STORE" --env p2 --jobs 2 "$P"; order p2 0 -; p2s=$SECS
python3 -I -c 'import sys; a, b = float(sys.argv[1]), float(sys.argv[2]); sys.exit(0 if b < 3.6 and b <= a - 0.4 else 1)' "$p1s" "$p2s" \
  || fail "p2 took ${p2s}s (p1 ${p1s}s), want under 3.6 s and at least 0.4 s less than p1"
run p3 --store "sqlite://$STORE" --env p3 --jobs 1 "$P"; order p3 0 d,a,b,c
evorder=$(python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
print(",".join(o for (o,) in db.execute("select obligation_id from evidence where environment_id = ? order by id", ("p2",))))' "$STORE")
echo "p2 evidence order: $evorder"
[ "$evorder" = a,b,c,d ] || fail "p2's evidence is in the order $evorder, want a,b,c,d"
# (2)
run q1 --store "sqlite://$STORE" --env q1 --jobs 2 "$Q"; order q1 0 a,b,c,d
run q2 --store "sqlite://$STORE" --env q2 --jobs 2 "$Q"; order q2 0 a,b,c,d
# (3)
run m1 --store memory --jobs 1 "$P"; order m1 0 a,b,c,d
# (4)
run r1 --store "sqlite://$STORE" --env r1 --jobs 2 --fail-fast "$R"; order r1 1 -
rec=$(python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
print(",".join(o for (o,) in db.execute("select obligation_id from evidence where environment_id = ? order by id", ("r1",))))' "$STORE")
echo "r1 recorded evidence for: $rec"
[ "$rec" = a ] || fail "setup: r1 recorded evidence for $rec, want only a"
run r2 --store "sqlite://$STORE" --env r2 --jobs 1 "$R"; order r2 1 b,c,d,a
finish
