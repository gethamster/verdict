# Shared by this change's scenarios, sourced after ../../lib/lib.sh.
# project DIR [RUN]: a committed project p in DIR with one check, RUN (`true`
# by default).
project() { mkdir -p "$1"; echo good > "$1/f"; check a "${2:-true}" | contract "$1"; commit "$1"; }
# work DB: one line per attempt DB (a SQLite store) holds, oldest first:
# `kind=K cost=C duration=D`, each as SQLite stores it (None when absent).
work() {
  python3 -I -c 'import sqlite3, sys
for row in sqlite3.connect(sys.argv[1]).execute(
        "select kind, cost_usd, duration_secs from attempts order by rowid"):
    print("kind=%r cost=%r duration=%r" % row)' "$1"
}
# same NAME WANT GOT: fail unless GOT is WANT.
same() { [ "$2" = "$3" ] || fail "$1: got [$3], want [$2]"; }
