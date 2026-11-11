#!/bin/sh
# The stored records don't change. Showing progress changes nothing that is
# recorded or printed as a record: the in-toto statement of a run that shows
# progress is the -q run's, and so is what a store keeps, read back with
# `show --format in-toto`. Compared without ids, timestamps, durations, the
# attempt and the runner id (compare-records.py), on the parallel-checks
# same-record contract (two checks behind optional obligations fail, one by
# its exit status, one by missing its expect text; the run accepts):
#  1. printed: -q against progress shown with the default number of jobs,
#     and against progress shown with --jobs 1, where checks wait;
#  2. stored, in two SQLite stores: a --jobs 1 run with progress shown
#     against a -q run, each read back with show.
# The machine size goes in no record: no value in the printed statements,
# the stored verdict as JSON or any row of either store mentions CPUs,
# memory or parallelism, or holds this machine's memory in bytes. And the
# stores' schema is the one in sqlite-schema.txt beside this script: no
# table or column was added for any of it.
# The contract does not say `parallel = true`, so every run runs its checks
# one at a time and records `jobs` 1, with or without --jobs.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
SCHEMA="$HERE/sqlite-schema.txt"
[ -s "$SCHEMA" ] || { echo "FAIL: the SQLite schema is missing: $SCHEMA"; exit 1; }
P="$W/p"; mkdir -p "$P"
contract "$P" <<'EOF'
[[check]]
id = "slow-pass"
run = "sleep 1.5; echo slow-ok"
expect = "slow-ok"

[[check]]
id = "fast-fail"
run = "exit 3"

[[check]]
id = "mid-pass"
run = "sleep 0.5"

[[check]]
id = "no-expect"
run = "echo nope"
expect = "wanted"

[[obligation]]
id = "o1-slow"
claim = "slow-pass passes"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "o2-fast-fail"
claim = "fast-fail passes"
falsifier = "it fails"
check = "fast-fail"
mandatory = false

[[obligation]]
id = "o3-mid"
claim = "mid-pass passes"
falsifier = "it fails"
check = "mid-pass"

[[obligation]]
id = "o4-slow-again"
claim = "slow-pass passes, seen by a second obligation"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "o5-no-expect"
claim = "no-expect prints what it should"
falsifier = "it does not"
check = "no-expect"
mandatory = false
EOF
commit "$P"

# run NAME CMD...: a run that must accept.
run() {
  rname=$1; shift
  cli "$rname" "$@"
  echo "$rname: exit $RC in ${SECS}s"
  [ "$RC" = 0 ] || fail "$rname: exit $RC, want 0 (accept) $(cerr "$rname")"
}
run quiet "$OV" run --format in-toto --store memory -q "$P"
run shown "$OV" run --format in-toto --store memory "$P"
run shown-jobs-1 "$OV" run --format in-toto --jobs 1 --store memory "$P"
python3 -I "$HERE/compare-records.py" "$W/quiet.out" "$W/shown.out" printed || FAILED=1
python3 -I "$HERE/compare-records.py" "$W/quiet.out" "$W/shown-jobs-1.out" "printed, --jobs 1" || FAILED=1

for s in 1 2; do
  cli "freeze-$s" "$OV" freeze --store "sqlite://$W/s$s.db" "$P"
  [ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr "freeze-$s")"; exit 1; }
done
run stored-shown "$OV" run --jobs 1 --store "sqlite://$W/s1.db" "$P"
run stored-quiet "$OV" run --store "sqlite://$W/s2.db" -q "$P"
run show-1 "$OV" show --format in-toto --store "sqlite://$W/s1.db" "$P"
run show-2 "$OV" show --format in-toto --store "sqlite://$W/s2.db" "$P"
run show-1-json "$OV" show --format json --store "sqlite://$W/s1.db" "$P"
python3 -I "$HERE/compare-records.py" "$W/show-2.out" "$W/show-1.out" stored || FAILED=1

set -- $(python3 -I "$HERE/machine.py")
python3 -I - "$2" "$4" "$SCHEMA" "$W/s1.db" "$W/s2.db" "$W/quiet.out" "$W/shown.out" "$W/shown-jobs-1.out" \
  "$W/show-1.out" "$W/show-2.out" "$W/show-1-json.out" <<'EOF' || FAILED=1
import re, sqlite3, sys
cpus, mem, schema, dbs, outs = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:6], sys.argv[6:]
size = re.compile(r"cpu|memory|parallelism|" + re.escape(mem), re.I)
bad = []
for db in dbs:
    con = sqlite3.connect(db)
    got = "\n".join("%s|%s|%s|%s" % r for r in con.execute(
        "select type, name, tbl_name, coalesce(sql, '') from sqlite_master order by type, name"))
    if got.strip() != open(schema).read().strip():
        bad.append("the schema of %s differs from sqlite-schema.txt" % db)
    for (t,) in con.execute("select name from sqlite_master where type = 'table'"):
        for row in con.execute('select * from "%s"' % t):
            for v in row:
                if v is not None and size.search(str(v)):
                    bad.append("%s, table %s holds %r" % (db, t, str(v)[:160]))
for o in outs:
    text = open(o, encoding="utf-8", errors="replace").read()
    for m in size.finditer(text):
        bad.append("%s mentions %r: ...%s..." % (o, m.group(0), text[max(0, m.start() - 60):m.end() + 60]))
print("machine size in the records: %s" % ("none" if not bad else "%d mentions" % len(bad)))
for b in bad[:8]:
    print("FAIL:", b)
sys.exit(1 if bad else 0)
EOF
finish
