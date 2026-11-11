# Helpers the scenarios of this contract add to ../../lib/lib.sh. Sourced
# right after it. `held` and `together` are the parallel-checks contract's.
. "$HERE/../parallel-checks/more.sh"

# tally DB: "attempts A evidence E verdicts V checks C" for the SQLite store
# DB, where C names the checks of its evidence rows (procedure_id), sorted
# and unique.
tally() {
  python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
n = {t: db.execute("select count(*) from " + t).fetchone()[0] for t in ("attempts", "evidence", "verdicts")}
checks = sorted({r[0] for r in db.execute("select procedure_id from evidence")})
print("attempts %d evidence %d verdicts %d checks %s" % (n["attempts"], n["evidence"], n["verdicts"], ",".join(checks) or "-"))' "$1"
}
# verdict FILE ARGS...: check the verdict in FILE (an in-toto statement or a
# verdict record as JSON, or Markdown with --markdown); see
# ../../lib/verdict.py. Prints what it found, and a FAIL line per problem,
# and marks this script failed.
verdict() { python3 -I "$LIB/verdict.py" "$@" || FAILED=1; }
