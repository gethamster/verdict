#!/bin/sh
# A contract with `parallel = true` runs its checks at once, as main does.
# Four checks of 2 s each log their start and end; each run is its own
# environment id on the same files, SQLite store, and accepts. No setting:
# the most at once is 4 (the four checks, on a machine whose default is 4 or
# more; could not run, exit 127, where it is less), the header
# says `4 at a time`, every piece of evidence has `jobs` 4 and the verdict a
# limitation with `at a time` or `at once` and 4. --jobs 2: most 2, `jobs` 2.
# $OSS_VERDICT_JOBS=3: most 3, `jobs` 3. And the same project with `parallel
# = false` instead (project q), --jobs 4: most 1, `jobs` 1.
. "$(dirname "$0")/../../lib/lib.sh"
DEF=$(default_jobs)
[ "$DEF" -ge 4 ] || { echo "could not run: the default jobs here ($DEF) is below 4 checks"; exit 127; }
STORE="$W/s.db"
L="$W/stamps"
P="$W/p"; Q="$W/q"
{ for i in 1 2 3 4; do check "c$i" "$(stamped "c$i" 2 "$L")"; done; } | contract "$P" p 'parallel = true'
commit "$P"
{ for i in 1 2 3 4; do check "c$i" "$(stamped "c$i" 2 "$L")"; done; } | contract "$Q" q 'parallel = false'
commit "$Q"
for d in "$P" "$Q"; do
  cli f "$OV" freeze --store "sqlite://$STORE" "$d"
  [ "$RC" = 0 ] || { echo "FAIL: setup: freeze $d: exit $RC $(cerr f)"; exit 1; }
done

# judge NAME ENVID WANT: the run NAME accepted, at most WANT ran at once (by
# the stamps in $L, then moved to NAME.stamps), every piece of evidence has
# jobs WANT, and, above 1, one limitation has `at a time` or `at once` and
# WANT.
judge() {
  jname=$1 jenv=$2 want=$3
  most=$(peak "$L")
  mv "$L" "$W/$jname.stamps" 2>/dev/null || true
  echo "$jname: exit $RC in ${SECS}s, most at once $most"
  [ "$RC" = 0 ] || fail "$jname: exit $RC, want 0 (accept) $(cerr "$jname")"
  [ "$most" = "$want" ] || fail "$jname: at most $most ran at once, want $want"
  python3 -I - "$jname" "$STORE" "$jenv" "$want" <<'PY' || FAILED=1
import json, re, sqlite3, sys
name, store, env, want = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
db = sqlite3.connect(store)
obs = [json.loads(o) for (o,) in db.execute("select observation from evidence where environment_id = ?", (env,))]
lims = [l for (j,) in db.execute("select limitations from verdicts where environment_id = ?", (env,)) for l in json.loads(j)]
said = [l for l in lims if re.search(r"at a time|at once", l, re.I)]
bad = []
if len(obs) != 4 or any(o.get("jobs") != want for o in obs):
    bad.append(f"{name}: evidence jobs {[o.get('jobs') for o in obs]}, want four {want}s")
if want > 1 and not (len(said) == 1 and re.search(r"(?<![\w.])%d(?![\w.])" % want, said[0])):
    bad.append(f"{name}: limitations {lims}, want one with 'at a time' or 'at once' and {want}")
if want == 1 and said:
    bad.append(f"{name}: a limitation speaks of concurrency: {said}")
for b in bad:
    print("FAIL: " + b)
sys.exit(1 if bad else 0)
PY
}

cli def --lock "$OV" run --store "sqlite://$STORE" --env def "$P"; judge def def 4
head -n 1 "$W/def.err" | grep -qE '(^|[^0-9])4 at a time' || fail "def: the header does not say 4 at a time: $(head -n 1 "$W/def.err")"
cli j2 --lock "$OV" run --store "sqlite://$STORE" --env j2 --jobs 2 "$P"; judge j2 j2 2
cli j3 --lock env OSS_VERDICT_JOBS=3 "$OV" run --store "sqlite://$STORE" --env j3 "$P"; judge j3 j3 3
cli qf --lock "$OV" run --store "sqlite://$STORE" --env qf --jobs 4 "$Q"; judge qf qf 1
finish
