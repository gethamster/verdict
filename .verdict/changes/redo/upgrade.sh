#!/bin/sh
# A store written by main (e7536bc, the commit before verdicts could be
# redone) upgrades in place: its verdicts read back as revision 1 and can
# be redone, verdicts stay insert-only, and main's CLI keeps working against
# the upgraded service. main's CLI and server are built from this
# repository's history into the scenarios' cache (old_build; could not run,
# exit 127, without that commit). Project u: check a passes only while
# a flag file exists (outside the judged files); check b (true).
#  (1) SQLite: main's CLI freezes u and runs it in e1 without the flag
#      (exit 1). Then the judged CLI: `show --env e1 --format json` exits 1
#      with revision 1; with the flag, `run --env e1 --redo "after upgrade"`
#      exits 0, and show gives revision 2, revises the first verdict. An
#      UPDATE or DELETE of a row of verdicts or verdict_obligations is
#      refused.
#  (2) Postgres 17 (Docker): main's server, with one token allowed every
#      operation; main's CLI freezes u and runs it in e1 without the flag
#      (exit 1). main's server stops, and the judged server starts on the
#      same database (with verdict:redo added to the token). The judged CLI:
#      show exits 1 with revision 1; with the flag, the redo exits 0, and
#      show gives revision 2. main's CLI: `show --env e1` exits 0 (the
#      newest), and `run --env e3` exits 0 (accept). An UPDATE or DELETE of a
#      row of oss_verdict.verdicts or oss_verdict.verdict_obligations is
#      refused.
. "$(dirname "$0")/../../lib/lib.sh"
old_build e7536bc
OK="$W/ok"
U="$W/u"; { check a "test -e $OK"; check b true; } | contract "$U" u
# Both builds must read the same tree. The earlier CLI only knows .oss-verdict.
mv "$U/.verdict" "$U/.oss-verdict"
commit "$U"
# json NAME KEY: KEY's value anywhere in NAME's stdout (JSON), or None.
json() { field "$W/$1.out" "$2"; }

# (1) SQLite.
DB="$W/u.db"; ST="sqlite://$DB"
cli of "$OLDCLI" freeze --store "$ST" "$U"
[ "$RC" = 0 ] || { echo "FAIL: setup: main's freeze: exit $RC $(cerr of)"; exit 1; }
cli or "$OLDCLI" run -q --store "$ST" --env e1 "$U"
[ "$RC" = 1 ] || { echo "FAIL: setup: main's run: exit $RC, want 1 $(cerr or)"; exit 1; }
cli s1 "$OV" show --store "$ST" --env e1 --format json "$U"; want s1 1
V1=$(json s1 id)
echo "sqlite: main's verdict $V1 reads as revision $(json s1 revision)"
[ "$(json s1 revision)" = 1 ] || fail "sqlite: main's verdict reads as revision $(json s1 revision), want 1"
touch "$OK"
cli d1 "$OV" run -q --store "$ST" --env e1 --redo "after upgrade" "$U"; want d1 0
cli s2 "$OV" show --store "$ST" --env e1 --format json "$U"; want s2 0
[ "$(json s2 revision)" = 2 ] || fail "sqlite: after the redo, revision $(json s2 revision), want 2"
[ "$(json s2 revises)" = "$V1" ] || fail "sqlite: after the redo, revises $(json s2 revises), want $V1"
for q in "UPDATE verdicts SET runner_id = 'x'" "DELETE FROM verdicts" \
         "UPDATE verdict_obligations SET reason = 'x'" "DELETE FROM verdict_obligations"; do
  if python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
try:
    db.execute(sys.argv[2]); db.commit()
except sqlite3.DatabaseError:
    sys.exit(1)' "$DB" "$q"; then
    fail "sqlite: after the upgrade, \"$q\" was allowed"
  fi
done
rm -f "$OK"

# (2) Postgres.
pg_up up
T=$(tok)
serve_with old "$OLDSRV" "$PGURL" OSS_VERDICT_CREDENTIALS="[$(cred c t "$T" "$ALL")]"
OLDPID=$SPID
cli pf env OSS_VERDICT_TOKEN="$T" "$OLDCLI" freeze --server "$URL" --tenant t "$U"
[ "$RC" = 0 ] || { echo "FAIL: setup: main's freeze (pg): exit $RC $(cerr pf)"; exit 1; }
cli pr env OSS_VERDICT_TOKEN="$T" "$OLDCLI" run -q --server "$URL" --tenant t --env e1 "$U"
[ "$RC" = 1 ] || { echo "FAIL: setup: main's run (pg): exit $RC, want 1 $(cerr pr)"; exit 1; }
kill "$OLDPID"; wait "$OLDPID" 2>/dev/null || true
serve_with new "$SRV" "$PGURL" OSS_VERDICT_CREDENTIALS="[$(cred c t "$T" "$ALL,\"verdict:redo\"")]"
cli p1 env OSS_VERDICT_TOKEN="$T" "$OV" show --server "$URL" --tenant t --env e1 --format json "$U"; want p1 1
P1=$(json p1 id)
echo "postgres: main's verdict $P1 reads as revision $(json p1 revision)"
[ "$(json p1 revision)" = 1 ] || fail "postgres: main's verdict reads as revision $(json p1 revision), want 1"
touch "$OK"
cli pd env OSS_VERDICT_TOKEN="$T" "$OV" run -q --server "$URL" --tenant t --env e1 --redo "after upgrade" "$U"; want pd 0
cli p2 env OSS_VERDICT_TOKEN="$T" "$OV" show --server "$URL" --tenant t --env e1 --format json "$U"; want p2 0
[ "$(json p2 revision)" = 2 ] || fail "postgres: after the redo, revision $(json p2 revision), want 2"
[ "$(json p2 revises)" = "$P1" ] || fail "postgres: after the redo, revises $(json p2 revises), want $P1"
cli os env OSS_VERDICT_TOKEN="$T" "$OLDCLI" show --server "$URL" --tenant t --env e1 "$U"; want os 0
cli o3 env OSS_VERDICT_TOKEN="$T" "$OLDCLI" run -q --server "$URL" --tenant t --env e3 "$U"; want o3 0
for q in "UPDATE oss_verdict.verdicts SET runner_id = 'x'" "DELETE FROM oss_verdict.verdicts" \
         "UPDATE oss_verdict.verdict_obligations SET reason = 'x'" "DELETE FROM oss_verdict.verdict_obligations"; do
  if docker exec "$PG" psql -q -v ON_ERROR_STOP=1 -U postgres -c "$q" >/dev/null 2>&1; then
    fail "postgres: after the upgrade, \"$q\" was allowed"
  fi
done
finish
