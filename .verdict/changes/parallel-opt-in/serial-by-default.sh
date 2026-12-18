#!/bin/sh
# A contract without `parallel = true` runs its checks one at a time, whatever
# --jobs or $OSS_VERDICT_JOBS say. Four checks of 2 s each log their start
# and end; each run is its own environment id on the same files, SQLite
# store. (a) No setting: at most 1 ran at once; it accepts; every piece of
# evidence has `jobs` 1 and no limitation speaks of concurrency (`at a time`,
# `at once`, `concurren`, `parallel`); the first stderr line, the header,
# says `1 at a time` or `one at a time`; some stderr line holds `parallel =
# true` (how to opt in), and none holds `--jobs`, `more CPUs` or `more
# memory`. (b) --jobs 4 and (c) $OSS_VERDICT_JOBS=4: at most 1 at once, `jobs`
# 1, it accepts, and some stderr line holds `parallel = true`. (d) -q --jobs
# 4: at most 1 at once, it accepts, stderr is empty. (e) --jobs 0 still exits
# 3 before any check starts.
. "$(dirname "$0")/../../lib/lib.sh"
STORE="$W/s.db"
P="$W/p"
L="$W/stamps"
{ for i in 1 2 3 4; do check "c$i" "$(stamped "c$i" 2 "$L")"; done; } | contract "$P"
commit "$P"
cli f "$OV" freeze --store "sqlite://$STORE" "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }

# serial NAME WANT_RC: the run NAME (just made, with its stamps in $L) ran at
# most one check at once and exited WANT_RC; its stamps move to NAME.stamps.
serial() {
  sname=$1 swant=$2
  most=$(peak "$L")
  mv "$L" "$W/$sname.stamps" 2>/dev/null || true
  echo "$sname: exit $RC in ${SECS}s, most at once $most; stderr: $(cerr "$sname")"
  [ "$RC" = "$swant" ] || fail "$sname: exit $RC, want $swant"
  [ "$most" = 1 ] || fail "$sname: at most $most checks ran at once, want 1"
}
# recorded NAME ENVID: every piece of evidence for ENVID has jobs 1, and no
# limitation of its verdict speaks of concurrency.
recorded() {
  python3 -I - "$1" "$STORE" "$2" <<'PY' || FAILED=1
import json, re, sqlite3, sys
name, store, env = sys.argv[1:4]
db = sqlite3.connect(store)
obs = [json.loads(o) for (o,) in db.execute("select observation from evidence where environment_id = ?", (env,))]
lims = [l for (j,) in db.execute("select limitations from verdicts where environment_id = ?", (env,)) for l in json.loads(j)]
bad = []
if len(obs) != 4 or any(o.get("jobs") != 1 for o in obs):
    bad.append(f"{name}: evidence jobs {[o.get('jobs') for o in obs]}, want four 1s")
loose = [l for l in lims if re.search(r"at a time|at once|concurren|parallel", l, re.I)]
if loose:
    bad.append(f"{name}: a limitation speaks of concurrency: {loose}")
for b in bad:
    print("FAIL: " + b)
sys.exit(1 if bad else 0)
PY
}
says_optin() { grep -qF 'parallel = true' "$W/$1.err" || fail "$1: no stderr line holds 'parallel = true'"; }

cli a --lock "$OV" run --store "sqlite://$STORE" --env a "$P"; serial a 0; recorded a a; says_optin a
head -n 1 "$W/a.err" | grep -qiE '(^|[^0-9])1 at a time|one at a time' \
  || fail "a: the header does not say 1 at a time: $(head -n 1 "$W/a.err")"
if grep -qiE -e '--jobs|more CPUs|more memory' "$W/a.err"; then
  fail "a: stderr suggests --jobs, more CPUs or more memory: $(grep -iE -e '--jobs|more CPUs|more memory' "$W/a.err" | head -n 2 | tr '\n' ' ')"
fi
cli b --lock "$OV" run --store "sqlite://$STORE" --env b --jobs 4 "$P"; serial b 0; recorded b b; says_optin b
cli c --lock env OSS_VERDICT_JOBS=4 "$OV" run --store "sqlite://$STORE" --env c "$P"; serial c 0; recorded c c; says_optin c
cli d --lock "$OV" run --store "sqlite://$STORE" --env d -q --jobs 4 "$P"; serial d 0
[ ! -s "$W/d.err" ] || fail "d: -q printed on stderr: $(cerr d)"
cli e "$OV" run --store "sqlite://$STORE" --env e --jobs 0 "$P"
echo "e: exit $RC: $(cerr e)"
[ "$RC" = 3 ] || fail "e: --jobs 0: exit $RC, want 3"
[ ! -s "$L" ] || fail "e: a check started"
finish
