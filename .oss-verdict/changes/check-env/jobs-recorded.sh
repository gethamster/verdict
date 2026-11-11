#!/bin/sh
# How many checks a run allowed at once is recorded. Call it J: the run's jobs
# (--jobs, else $OSS_VERDICT_JOBS, else the default), but no more than the
# number of checks it runs. Every piece of evidence the run records has, in
# its observation, a key `jobs` whose value is J (an integer). When J is above
# 1, the verdict's limitations hold exactly one entry that says `at a time` or
# `at once` (any case) and has J as a whole number, and the report the run
# prints has a line holding that entry; the entry says nothing of `stopped
# early`, `fail-fast` or `fail fast`. When J is 1, no limitation says `at a
# time`, `at once`, `concurren`, `parallel` or `--jobs`.
# Cases, each its own environment id on the same files (SQLite store, a
# contract that says `parallel = true`, without which checks run one at a
# time, with three checks of `sleep 1`, each behind a mandatory obligation,
# accepting):
# --jobs 2 -> 2; --jobs 1 -> 1; $OSS_VERDICT_JOBS=2 -> 2; no setting -> 3
# (the three checks, on a machine whose default is 3 or more; could not run,
# exit 127, where it is less); and a project with one check, --jobs 8 -> 1.
# Each run accepts (exit 0).
. "$(dirname "$0")/../../lib/lib.sh"
DEF=$(default_jobs)
echo "this machine: default jobs $DEF"
[ "$DEF" -ge 3 ] || { echo "could not run: the default jobs here ($DEF) is below 3 checks"; exit 127; }

STORE="$W/j.db"
P="$W/p"
{ check a "sleep 1"; check b "sleep 1"; check c "sleep 1"; } | contract "$P" p 'parallel = true'
commit "$P"
ONE="$W/one"
check only "true" | contract "$ONE" one 'parallel = true'
commit "$ONE"
cli f1 "$OV" freeze --store "sqlite://$STORE" "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f1)"; exit 1; }
cli f2 "$OV" freeze --store "sqlite://$STORE" "$ONE"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze one: exit $RC $(cerr f2)"; exit 1; }

# judge NAME ENVID WANT: the run NAME (just made, environment ENVID) accepted
# and recorded J = WANT as above.
judge() {
  jname=$1 jenv=$2 want=$3
  [ "$RC" = 0 ] || fail "$jname: exit $RC, want 0 (accept) $(cerr "$jname")"
  python3 -I - "$jname" "$STORE" "$jenv" "$want" "$W/$jname.out" <<'PY' || FAILED=1
import json, re, sqlite3, sys
name, store, env, want, out = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4]), sys.argv[5]
db = sqlite3.connect(store)
bad = []
rows = db.execute("select limitations from verdicts where environment_id = ?", (env,)).fetchall()
obs = [json.loads(o) for (o,) in db.execute("select observation from evidence where environment_id = ?", (env,))]
lims = json.loads(rows[0][0]) if len(rows) == 1 else None
print(f"{name}: verdicts {len(rows)}, limitations {lims}, evidence jobs {[o.get('jobs') for o in obs]}")
if lims is None:
    bad.append(f"{name}: {len(rows)} verdicts for {env}, want 1")
    lims = []
if not obs:
    bad.append(f"{name}: no evidence for {env}")
for o in obs:
    if type(o.get("jobs")) is not int or o["jobs"] != want:
        bad.append(f"{name}: an observation's jobs is {o.get('jobs')!r}, want {want}")
said = [l for l in lims if re.search(r"at a time|at once", l, re.I)]
if want > 1:
    if len(said) != 1:
        bad.append(f"{name}: {len(said)} limitations say 'at a time' or 'at once', want 1")
    else:
        l = said[0]
        if not re.search(r"(?<![\w.])%d(?![\w.])" % want, l):
            bad.append(f"{name}: the limitation does not hold {want} as a whole number: {l!r}")
        if re.search(r"stopped early|fail-fast|fail fast", l, re.I):
            bad.append(f"{name}: the limitation speaks of stopping early or fail-fast: {l!r}")
        text = open(out).read()
        if l not in text:
            bad.append(f"{name}: the printed report has no line holding the limitation {l!r}")
else:
    loose = [l for l in lims if re.search(r"at a time|at once|concurren|parallel|--jobs", l, re.I)]
    if loose:
        bad.append(f"{name}: J is 1 but a limitation speaks of concurrency: {loose}")
for b in bad:
    print("FAIL: " + b)
sys.exit(1 if bad else 0)
PY
}

cli j2 "$OV" run --store "sqlite://$STORE" --env j2 --jobs 2 "$P"; judge j2 j2 2
cli j1 "$OV" run --store "sqlite://$STORE" --env j1 --jobs 1 "$P"; judge j1 j1 1
cli jenv env OSS_VERDICT_JOBS=2 "$OV" run --store "sqlite://$STORE" --env jenv "$P"; judge jenv jenv 2
cli jdef "$OV" run --store "sqlite://$STORE" --env jdef "$P"; judge jdef jdef 3
cli jone "$OV" run --store "sqlite://$STORE" --env jone --jobs 8 "$ONE"; judge jone jone 1
finish
