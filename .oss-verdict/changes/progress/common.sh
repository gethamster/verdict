# Helpers for the progress scenarios, sourced by each one after
# ../../lib/lib.sh: checks that mark when they start and end, runs whose
# stderr lines are stamped with the time they came (stamp.py), and the
# reading of the progress they show (progress.py).

# Markers: each scenario check touches $M/<id>.start first and $M/<id>.end
# last, and stamp.py notes when they appear.
M="$W/m"
mkdir -p "$M"

# marked ID SECS [EXIT] [MANDATORY]: a [[check]] that touches its markers and
# sleeps SECS between them, then exits EXIT (default 0), and an obligation
# of the same id on it (mandatory unless MANDATORY is false). Printed for a
# contract's stdin.
marked() {
  printf '[[check]]\nid = "%s"\nrun = "touch %s/%s.start; sleep %s; touch %s/%s.end; exit %s"\n\n' \
    "$1" "$M" "$1" "$2" "$M" "$1" "${3:-0}"
  printf '[[obligation]]\nid = "%s"\nclaim = "%s passes"\nfalsifier = "it fails"\ncheck = "%s"\nmandatory = %s\n\n' \
    "$1" "$1" "$1" "${4:-true}"
}
# unmark: remove the markers of the last timed run, by their own names.
unmark() { find "$M" -type f \( -name '*.start' -o -name '*.end' \) -exec rm -f {} +; }
# timed NAME CMD...: like `cli NAME --lock CMD...`, with the markers of the
# run before cleared, and each stderr line and marker stamped with the time
# it came (stamp.py) in $W/NAME.log. Sets RC and SECS.
timed() {
  tname=$1; shift
  unmark
  set +e
  python3 -I "$HERE/stamp.py" --lock --limit 300 --out "$W/$tname.out" --err "$W/$tname.err" \
    --log "$W/$tname.log" --markers "$M" -- "$@"
  RC=$?
  set -e
  SECS=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["secs"])' "$W/$tname.log" \
    2>/dev/null || echo 9999)
}
# progress NAME ARGS...: check the progress run NAME showed; see progress.py.
# Prints what it read and a FAIL line per problem, and marks this script
# failed.
progress() { pname=$1; shift; python3 -I "$HERE/progress.py" "$W/$pname.log" --name "$pname" "$@" || FAILED=1; }
# held STORE_DB: how many attempts, evidence, verdicts, verdict rows and
# check runs the SQLite store at STORE_DB holds, summed.
held() {
  python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
print(sum(db.execute("select count(*) from " + t).fetchone()[0]
          for t in ("attempts", "evidence", "verdicts", "verdict_obligations", "check_runs")))' "$1"
}
# tally STORE_DB: "attempts A evidence E verdicts V" for the SQLite store, and
# the checks its evidence rows name (procedure_id), sorted and unique.
tally() {
  python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
n = {t: db.execute("select count(*) from " + t).fetchone()[0] for t in ("attempts", "evidence", "verdicts")}
checks = sorted({r[0] for r in db.execute("select procedure_id from evidence")})
print("attempts %d evidence %d verdicts %d checks %s" % (n["attempts"], n["evidence"], n["verdicts"], ",".join(checks) or "-"))' "$1"
}
# claims FILE NOT ALL: no line of FILE (a run's stderr) gives one of the
# checks NOT a result: those checks did not end with a pass or a fail. ALL
# lists every check of the scenario (both comma-separated). A result is
# `pass(ed)` or `fail(ed)` (any case; `fail-fast` and `fail fast` are not
# results), and it is given to the check named nearest to it on its line,
# counting the characters between them, so `breaker failed, sleeper
# stopped` gives sleeper none. Prints each such line as a FAIL and marks
# this script failed.
claims() {
  python3 -I -c 'import re, sys
text = open(sys.argv[1], encoding="utf-8", errors="replace").read().splitlines()
res = re.compile(r"(?<![A-Za-z])(pass(ed)?|fail(ed)?)(?![A-Za-z])(?![-_ ]fast)", re.I)
words = {c: re.compile(r"(?<![A-Za-z0-9_-])" + re.escape(c) + r"(?![A-Za-z0-9_-])")
         for c in sys.argv[3].split(",")}
bad = 0
for line in text:
    names = [(c, m.start(), m.end()) for c, w in words.items() for m in w.finditer(line)]
    for r in res.finditer(line):
        if not names:
            continue
        gap = lambda n: r.start() - n[2] if r.start() >= n[2] else n[1] - r.end()
        who = min(names, key=gap)[0]
        if who in sys.argv[2].split(","):
            print("FAIL: stderr gives %s a result (%s), but it did not end with one: %r"
                  % (who, r.group(0), line[:200]))
            bad = 1
sys.exit(bad)' "$1" "$2" "$3" || FAILED=1
}
# verdict FILE ARGS...: check the verdict in FILE (an in-toto statement or a
# verdict record as JSON, or Markdown with --markdown); see verdict.py. Prints
# what it found, and a FAIL line per problem, and marks this script failed.
verdict() { python3 -I "$LIB/verdict.py" "$@" || FAILED=1; }
