#!/bin/sh
# A contract is passed once. Project r (one file, committed) and, outside
# it, scope.md (thread scope, check `true`), copy.md (thread scope again,
# check `echo copy`) and other.md (thread other, check `true`).
# For `freeze`, `run -q` and `show`, each of these exits 3 with one line on
# stderr that names both files as given:
#  - `--contract scope.md --contract scope.md` (the path is there twice);
#  - `--contract scope.md --contract ./scope.md` by its other path,
#    `<folder>/./scope.md`;
#  - `--contract scope.md --contract copy.md` (two documents for one project
#    and thread), where the line also names the thread.
# Afterwards the store holds no contract.
# Then `freeze` with scope.md and other.md exits 0 and the store holds 2
# contracts; `run -q` with scope.md twice still exits 3, and the store holds
# no verdict.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; commit "$P"
# doc NAME THREAD RUN: $W/NAME.md, a document whose contract, for THREAD,
# has the check RUN.
doc() {
  check a "$3" | mk "$W" tmp.toml "$2"
  { printf '# %s\n\n```toml oss-verdict-contract\n' "$1"; cat "$W/tmp.toml"; printf '```\n'; } > "$W/$1.md"
}
doc scope scope true; doc copy scope "echo copy"; doc other other true
DB="$W/s.db"; ST="sqlite://$DB"
S="$W/scope.md"; S2="$W/./scope.md"; C="$W/copy.md"

# twice NAME FIRST SECOND CMD...: CMD with --contract FIRST --contract
# SECOND exits 3 with one line on stderr that names both.
twice() {
  tname=$1 tfirst=$2 tsecond=$3; shift 3
  cli "$tname" "$OV" "$@" --store "$ST" --contract "$tfirst" --contract "$tsecond" "$P"; want "$tname" 3
  [ "$(lines "$W/$tname.err")" = 1 ] || fail "$tname: stderr is not one line: $(cerr "$tname")"
  if [ "$tfirst" = "$tsecond" ]; then
    n=$(grep -oF "$tfirst" "$W/$tname.err" | wc -l | tr -d ' ')
    [ "$n" = 2 ] || fail "$tname: stderr names $tfirst $n times, want 2: $(cerr "$tname")"
  else
    for f in "$tfirst" "$tsecond"; do
      grep -qF "$f" "$W/$tname.err" || fail "$tname: stderr does not name $f: $(cerr "$tname")"
    done
  fi
}
for cmd in freeze run show; do
  case $cmd in run) q=-q ;; *) q="" ;; esac
  # $q is empty or one word.
  twice "same-$cmd" "$S" "$S" "$cmd" $q
  twice "path-$cmd" "$S" "$S2" "$cmd" $q
  twice "copy-$cmd" "$S" "$C" "$cmd" $q
  grep -q 'scope' "$W/copy-$cmd.err" || fail "copy-$cmd: stderr does not name the thread: $(cerr "copy-$cmd")"
done
echo "same: $(cerr same-freeze)"; echo "path: $(cerr path-freeze)"; echo "copy: $(cerr copy-freeze)"
if [ -f "$DB" ]; then
  [ "$(rows "$DB" eval_contracts)" = 0 ] || fail "the store holds $(rows "$DB" eval_contracts) contracts, want 0"
fi

cli ok "$OV" freeze --store "$ST" --contract "$S" --contract "$W/other.md" "$P"; want ok 0
if [ -f "$DB" ]; then
  [ "$(rows "$DB" eval_contracts)" = 2 ] || fail "ok: the store holds $(rows "$DB" eval_contracts) contracts, want 2"
  twice late "$S" "$S" run -q
  [ "$(verdicts "$DB")" = 0 ] || fail "late: the store holds $(verdicts "$DB") verdicts, want 0"
else
  fail "ok: nothing was frozen"
fi
finish
