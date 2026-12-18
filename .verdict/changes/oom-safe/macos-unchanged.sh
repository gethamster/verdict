#!/bin/sh
# On macOS, where no OOM counter is read, a run outside any container behaves
# as before. The repository's CLI, built here, on scenario projects:
#  1. Default jobs: N + 2 checks that each log their start and end around a
#     4 s sleep, under a contract that says `parallel = true`, where
#     N = max(1, min(CPUs, floor(physical memory / 2 GiB))) (default_jobs in
#     ../../lib/lib.sh). The run accepts and the most checks at once is N. On
#     a Mac with at least 2 GiB per CPU that is the number of CPUs.
#  2. A check that passes and an ordinary check that fails, both mandatory,
#     into a SQLite store, progress shown (no -q): the run rejects (exit 1);
#     the store holds one attempt, a pass and a fail, and one verdict,
#     reject; no stderr line says out of memory or OOM.
#  3. A check that kills itself with SIGKILL (`kill -9 $$`): could not run:
#     exit 3, the error names the check, nothing is recorded and show finds
#     no verdict.
#  4. -q on a run that accepts: exit 0 and nothing at all on stderr.
# Could not run (127) on any other OS.
[ "$(uname -s)" = Darwin ] || { echo "could not run: this check is about macOS, and this is $(uname -s)"; exit 127; }
. "$(dirname "$0")/../../lib/lib.sh"
# held DB: "attempts A evidence E verdicts V verdict_obligations O
# check_runs C decisions D results R" for the SQLite store DB: its row
# counts, its verdicts' decisions and each obligation's evidence results.
held() {
  python3 -I -c 'import json, sqlite3, sys
db = sqlite3.connect(sys.argv[1])
n = {t: db.execute("select count(*) from " + t).fetchone()[0]
     for t in ("attempts", "evidence", "verdicts", "verdict_obligations", "check_runs")}
dec = [d for (d,) in db.execute("select decision from verdicts order by id")]
ev = ["%s=%s" % (o, json.loads(x).get("result")) for o, x in db.execute("select obligation_id, observation from evidence order by id")]
print("attempts %d evidence %d verdicts %d verdict_obligations %d check_runs %d decisions %s results %s"
      % (n["attempts"], n["evidence"], n["verdicts"], n["verdict_obligations"], n["check_runs"],
         ",".join(dec) or "-", ",".join(ev) or "-"))' "$1"
}
WANT=$(default_jobs)
N=$((WANT + 2))
echo "this Mac: $(sysctl -n hw.ncpu) CPUs, $(sysctl -n hw.memsize) bytes of memory: the default is $WANT; $N checks"

P1="$W/p1"; mkdir -p "$P1"
i=1
while [ "$i" -le "$N" ]; do
  check "c$i" "$(stamped "c$i" 4 "$W/stamps.log")"
  i=$((i + 1))
done | contract "$P1" p 'parallel = true'
commit "$P1"
: > "$W/stamps.log"
cli default --lock "$OV" run --store memory -q "$P1"
MOST=$(peak "$W/stamps.log")
echo "1. default jobs: exit $RC in ${SECS}s; most at once: $MOST of $(($(lines "$W/stamps.log") / 2)) checks, want $WANT of $N"
[ "$RC" = 0 ] || fail "1: exit $RC, want 0 (accept) $(cerr default)"
[ "$(lines "$W/stamps.log")" = $((N * 2)) ] || fail "1: the log holds $(lines "$W/stamps.log") stamps, want $((N * 2))"
[ "$MOST" = "$WANT" ] || fail "1: $MOST checks ran at once by default, want $WANT"

P2="$W/p2"; mkdir -p "$P2"
{ check ok "true"; check bad "exit 1"; } | contract "$P2"
commit "$P2"
cli freeze-2 "$OV" freeze --store "sqlite://$W/s2.db" "$P2"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr freeze-2)"; exit 1; }
cli run-2 "$OV" run --store "sqlite://$W/s2.db" "$P2"
r=$(held "$W/s2.db")
echo "2. a pass and an ordinary fail: exit $RC; store: $r"
[ "$RC" = 1 ] || fail "2: exit $RC, want 1 (reject) $(cerr run-2)"
[ "$r" = "attempts 1 evidence 2 verdicts 1 verdict_obligations 2 check_runs 0 decisions reject results ok=pass,bad=fail" ] \
  || fail "2: the store holds $r, want one attempt, a pass for ok, a fail for bad and one verdict, reject"
if grep -qiE 'out of memory|\boom\b' "$W/run-2.err"; then fail "2: stderr says out of memory: $(cerr run-2)"; fi

P3="$W/p3"; mkdir -p "$P3"
check selfkill 'kill -9 $$' | contract "$P3"
commit "$P3"
cli freeze-3 "$OV" freeze --store "sqlite://$W/s3.db" "$P3"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr freeze-3)"; exit 1; }
cli run-3 "$OV" run --store "sqlite://$W/s3.db" "$P3"
r=$(held "$W/s3.db")
echo "3. a check stopped by SIGKILL: exit $RC; store: $r; stderr: $(cerr run-3)"
[ "$RC" = 3 ] || fail "3: exit $RC, want 3 (could not run)"
grep -q 'selfkill' "$W/run-3.err" || fail "3: the error does not name the check selfkill"
[ "$r" = "attempts 0 evidence 0 verdicts 0 verdict_obligations 0 check_runs 0 decisions - results -" ] \
  || fail "3: the store holds $r, want nothing"
cli show-3 "$OV" show --store "sqlite://$W/s3.db" "$P3"
[ "$RC" = 2 ] || fail "3: show after the run: exit $RC, want 2 (no verdict) $(cerr show-3)"

P4="$W/p4"; mkdir -p "$P4"
check ok "true" | contract "$P4"
commit "$P4"
cli run-4 "$OV" run --store memory -q "$P4"
echo "4. -q, accept: exit $RC; stderr bytes: $(wc -c < "$W/run-4.err" | tr -d ' ')"
[ "$RC" = 0 ] || fail "4: exit $RC, want 0 (accept) $(cerr run-4)"
[ ! -s "$W/run-4.err" ] || fail "4: -q printed on stderr: $(cerr run-4)"
finish
