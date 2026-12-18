#!/bin/sh
# The case that made parallel opt-in: two checks that share a file. Check a
# writes `a` to a file outside the judged files, sleeps 2 s and requires it
# still to read `a`; check b sleeps 1 s and writes `b` to it. Run one after
# the other (a first, as the obligations name them) both pass; run together,
# b overwrites a's file and a fails. Without `parallel` (project n), the run
# accepts with no setting, with --jobs 2 and with $OSS_VERDICT_JOBS=4. With
# `parallel = true` (project y) and --jobs 2, it rejects (exit 1): a's
# evidence is a fail, and the verdict has a limitation with `at a time` or
# `at once` and 2. Each run is its own environment id, SQLite store.
. "$(dirname "$0")/../../lib/lib.sh"
STORE="$W/s.db"
F="$W/shared"
pair() { check a "echo a > $F; sleep 2; grep -qx a $F"; check b "sleep 1; echo b > $F"; }
N="$W/n"; Y="$W/y"
pair | contract "$N" n; commit "$N"
pair | contract "$Y" y 'parallel = true'; commit "$Y"
for d in "$N" "$Y"; do
  cli f "$OV" freeze --store "sqlite://$STORE" "$d"
  [ "$RC" = 0 ] || { echo "FAIL: setup: freeze $d: exit $RC $(cerr f)"; exit 1; }
done
cli n0 --lock "$OV" run --store "sqlite://$STORE" --env n0 "$N"
echo "n0 (no setting): exit $RC"; [ "$RC" = 0 ] || fail "n0: exit $RC, want 0 (accept) $(cerr n0)"
cli n2 --lock "$OV" run --store "sqlite://$STORE" --env n2 --jobs 2 "$N"
echo "n2 (--jobs 2): exit $RC"; [ "$RC" = 0 ] || fail "n2: exit $RC, want 0 (accept) $(cerr n2)"
cli n4 --lock env OSS_VERDICT_JOBS=4 "$OV" run --store "sqlite://$STORE" --env n4 "$N"
echo "n4 (\$OSS_VERDICT_JOBS=4): exit $RC"; [ "$RC" = 0 ] || fail "n4: exit $RC, want 0 (accept) $(cerr n4)"
cli y2 --lock "$OV" run --store "sqlite://$STORE" --env y2 --jobs 2 "$Y"
echo "y2 (parallel = true, --jobs 2): exit $RC"
[ "$RC" = 1 ] || fail "y2: exit $RC, want 1 (reject) $(cerr y2)"
python3 -I - "$STORE" <<'PY' || FAILED=1
import json, re, sqlite3, sys
db = sqlite3.connect(sys.argv[1])
res = {p: json.loads(o).get("result") for p, o in
       db.execute("select procedure_id, observation from evidence where environment_id = 'y2'")}
lims = [l for (j,) in db.execute("select limitations from verdicts where environment_id = 'y2'") for l in json.loads(j)]
print(f"y2: results {res}; limitations {lims}")
bad = []
if res.get("a") != "fail":
    bad.append(f"y2: a's evidence is {res.get('a')}, want fail")
if not any(re.search(r"at a time|at once", l, re.I) and re.search(r"(?<![\w.])2(?![\w.])", l) for l in lims):
    bad.append("y2: no limitation says the checks ran up to 2 at a time")
for b in bad:
    print("FAIL: " + b)
sys.exit(1 if bad else 0)
PY
finish
