# Helpers the scenarios of this contract add to ../../lib/lib.sh. Sourced
# right after it.

# held DB: how many attempts, evidence, verdicts, verdict rows and check
# runs the SQLite store DB holds, summed.
held() {
  python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
print(sum(db.execute("select count(*) from " + t).fetchone()[0]
          for t in ("attempts", "evidence", "verdicts", "verdict_obligations", "check_runs")))' "$1"
}
# together N: this machine's default allows N checks at once, as the
# scenario needs under `parallel = true`; else could not run (exit 127).
together() {
  tj=$(default_jobs)
  [ "$tj" -ge "$1" ] || { echo "could not run: the default here is $tj checks at once, the scenario needs $1"; exit 127; }
}
