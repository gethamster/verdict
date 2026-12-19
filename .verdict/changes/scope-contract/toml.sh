#!/bin/sh
# A TOML contract file behaves as before. main's CLI (e568b33) is built
# from this repository's history into the scenarios' cache (old_build; could
# not run, exit 127, without that commit). Project r (one file, committed)
# with a standing contract whose check is `true`; outside it, x.toml (thread
# x, check `echo out; true`) and y.toml (thread y, check `echo out; false`).
# Each CLI works on a SQLite store of its own, given by the same relative
# name from a folder of its own, so the command lines are the same.
# For the standing contract, x.toml and y.toml, on both CLIs:
#  - `freeze`: the same exit code, and stdout and stderr byte for byte the
#    same.
#  - `run --brief --env e`: the same exit code (0, 0 and 1), and stdout and
#    stderr the same once every number before `s` or `ms` (a measured time)
#    is masked.
# No output of the judged CLI holds "contract source".
. "$(dirname "$0")/../../lib/lib.sh"
old_build e568b33
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; simple "$P"
# Both builds must read the same tree. The earlier CLI only knows .oss-verdict.
mv "$P/.verdict" "$P/.oss-verdict"
commit "$P"
check a "echo out; true" | mk "$W" x.toml x
check a "echo out; false" | mk "$W" y.toml y
mkdir -p "$W/new" "$W/old"
mask() { sed -E 's/[0-9]+(\.[0-9]+)? ?(ms|s)([^a-z]|$)/N \2\3/g' "$1"; }
# both NAME CMD...: CMD by the judged CLI (new-NAME) and by main's
# (old-NAME), each from its own folder; sets NRC and ORC.
both() {
  bname=$1; shift
  cd "$W/new"; cli "new-$bname" "$OV" "$@"; NRC=$RC
  cd "$W/old"; cli "old-$bname" "$OLDCLI" "$@"; ORC=$RC
  cd "$ROOT"
  [ "$NRC" = "$ORC" ] || fail "$bname: exit $NRC, main's exits $ORC $(cerr "new-$bname")"
  if grep -q "contract source" "$W/new-$bname.out" "$W/new-$bname.err"; then
    fail "$bname: a contract source line for a TOML file"
  fi
}
for c in standing x y; do
  case $c in standing) set -- ;; *) set -- --contract "$W/$c.toml" ;; esac
  both "f-$c" freeze --store sqlite://s.db "$@" "$P"
  [ "$NRC" = 0 ] || fail "f-$c: exit $NRC, want 0"
  for s in out err; do
    cmp -s "$W/new-f-$c.$s" "$W/old-f-$c.$s" || fail "f-$c: std$s differs from main's: $(head -c 300 "$W/new-f-$c.$s")"
  done
  both "r-$c" run --brief --store sqlite://s.db --env e "$@" "$P"
  case $c in y) wantrc=1 ;; *) wantrc=0 ;; esac
  [ "$NRC" = "$wantrc" ] || fail "r-$c: exit $NRC, want $wantrc"
  for s in out err; do
    mask "$W/new-r-$c.$s" > "$W/n"; mask "$W/old-r-$c.$s" > "$W/o"
    cmp -s "$W/n" "$W/o" || fail "r-$c: std$s differs from main's: $(diff "$W/o" "$W/n" | head -n 6 | tr '\n' ' ')"
  done
  echo "$c: freeze $(lines "$W/new-f-$c.out")+$(lines "$W/new-f-$c.err") lines, run $(lines "$W/new-r-$c.out")+$(lines "$W/new-r-$c.err") lines, as main's"
done
finish
