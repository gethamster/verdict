#!/bin/sh
# A check that changes the judged files is still caught, however little it
# changes, as it was before the CLI kept anything between runs. In a
# committed project whose one check runs a script outside the judged files,
# each case is run on a fresh copy of the project, SQLite store, after a run
# that left whatever the CLI keeps (another environment id, a check that
# changes nothing): (1) the check rewrites a tracked file with other bytes
# of the same size and sets its mtime back to the nanosecond; (2) the same,
# but the size changes too; (3) the check only touches a file (same bytes,
# new mtime). The CLI exits 3, 3 and 0, as the CLI at b9f2d9c did, and in
# (1) and (2) its stderr names the changed file.
. "$(dirname "$0")/../../lib/lib.sh"
mkdir -p "$W/bin"
cat > "$W/bin/same-size-back.py" <<'PY'
import os, sys
p, grow = sys.argv[1], len(sys.argv) > 2
if os.path.exists(os.environ.get("ARMED", "/nonexistent")):
    st = os.stat(p)
    data = open(p, "rb").read()
    with open(p, "wb") as f:
        f.write(bytes((b + 1) % 256 for b in data) + (b"x" if grow else b""))
    os.utime(p, ns=(st.st_atime_ns, st.st_mtime_ns))
PY
cat > "$W/bin/touch-only.sh" <<'EOF'
[ -e "$ARMED" ] && touch "$1"
exit 0
EOF
# A project whose check runs CMD; ARMED names a file outside the project
# whose presence makes the check act.
mkproj() {
  mkdir -p "$1"
  python3 -I "$HERE/gen.py" "$1" 50 1024
  check a "$2" | contract "$1"
  commit "$1"
}
# case_ NAME CMD WANT: the armed run of a project whose check runs CMD exits WANT.
case_() {
  kname=$1 kcmd=$2 mrc=$3
  mkproj "$W/$kname-new" "$kcmd"
  # first a run that changes nothing, then the armed one
  "$OV" freeze --store "sqlite://$W/$kname-new.db" "$W/$kname-new" >/dev/null 2>&1
  cli "$kname-warm" env ARMED="$W/not-armed" "$OV" run -q --store "sqlite://$W/$kname-new.db" --env warm "$W/$kname-new"
  wrc=$RC
  [ "$wrc" = 0 ] || fail "($kname) the warm-up run (nothing changed): exit $wrc, want 0 $(cerr "$kname-warm")"
  touch "$W/armed-$kname-new"
  cli "$kname-new" env ARMED="$W/armed-$kname-new" "$OV" run -q --store "sqlite://$W/$kname-new.db" --env x "$W/$kname-new"
  echo "($kname) warm-up exit $wrc; armed exit $RC: $(cerr "$kname-new")"
  [ "$RC" = "$mrc" ] || fail "($kname) the CLI exits $RC, want $mrc"
  if [ "$mrc" = 3 ]; then
    grep -q "f00001" "$W/$kname-new.err" || fail "($kname) the CLI does not name the changed file"
  fi
}
case_ 1 "python3 -I $W/bin/same-size-back.py src/d0000/f00001.txt" 3
case_ 2 "python3 -I $W/bin/same-size-back.py src/d0000/f00001.txt grow" 3
case_ 3 "sh $W/bin/touch-only.sh src/d0000/f00001.txt" 0
finish
