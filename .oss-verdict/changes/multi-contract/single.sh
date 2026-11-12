#!/bin/sh
# One `--contract` behaves as before. The CLI before this change (2f86460)
# is built from this repository's history into the scenarios' cache
# (old_build; could not run, exit 127, without that commit). Project r (one
# file, committed); outside it, yes.md (thread yes, check `echo out; true`)
# and no.md (thread no, check `echo out; false`), documents holding a
# contract, and x.toml (thread x, check `true`). Each CLI works on a SQLite
# store of its own, given by the same relative name from a folder of its
# own, so the command lines are the same.
# For yes.md, no.md and x.toml, each as the one `--contract`, on both CLIs:
#  - `freeze`: the same exit code (0), and stdout and stderr byte for byte
#    the same.
#  - `run --env e`, `run --brief --env b` and `show --env e`: the same exit
#    code (0, 1 and 0), and stdout and stderr the same once every number
#    before `s` or `ms` (a measured time) is masked.
# The judged CLI's `run --env e` prints the verdict itself on stdout (a
# `## oss-verdict:` heading), not a line per contract, and for the two
# documents exactly one contract source line on stderr.
. "$(dirname "$0")/../../lib/lib.sh"
old_build 2f86460
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; commit "$P"
for t in yes no; do
  case $t in yes) run="echo out; true" ;; *) run="echo out; false" ;; esac
  check a "$run" | mk "$W" tmp.toml "$t"
  { printf '# %s\n\n```toml oss-verdict-contract\n' "$t"; cat "$W/tmp.toml"; printf '```\n'; } > "$W/$t.md"
done
check a true | mk "$W" x.toml x
mkdir -p "$W/new" "$W/old"
mask() { sed -E 's/[0-9]+(\.[0-9]+)? ?(ms|s)([^a-z]|$)/N \2\3/g' "$1"; }
# both NAME WANT MASKED CMD...: CMD by the judged CLI (new-NAME) and by the
# earlier one (old-NAME), each from its own folder: both exit WANT, with the
# same stdout and stderr (once masked, when MASKED is yes).
both() {
  bname=$1 bwant=$2 bmasked=$3; shift 3
  cd "$W/new"; cli "new-$bname" "$OV" "$@"; NRC=$RC
  cd "$W/old"; cli "old-$bname" "$OLDCLI" "$@"; ORC=$RC
  cd "$ROOT"
  [ "$NRC" = "$ORC" ] || fail "$bname: exit $NRC, the earlier CLI exits $ORC $(cerr "new-$bname")"
  [ "$NRC" = "$bwant" ] || fail "$bname: exit $NRC, want $bwant"
  for s in out err; do
    if [ "$bmasked" = yes ]; then
      mask "$W/new-$bname.$s" > "$W/n"; mask "$W/old-$bname.$s" > "$W/o"
    else
      cp "$W/new-$bname.$s" "$W/n"; cp "$W/old-$bname.$s" "$W/o"
    fi
    cmp -s "$W/n" "$W/o" || fail "$bname: std$s differs from the earlier CLI's: $(diff "$W/o" "$W/n" | head -n 6 | tr '\n' ' ')"
  done
}
for c in yes.md no.md x.toml; do
  case $c in no.md) wantrc=1 ;; *) wantrc=0 ;; esac
  both "f-$c" 0 no freeze --store sqlite://s.db --contract "$W/$c" "$P"
  both "r-$c" "$wantrc" yes run --store sqlite://s.db --env e --contract "$W/$c" "$P"
  both "b-$c" "$wantrc" yes run --brief --store sqlite://s.db --env b --contract "$W/$c" "$P"
  both "s-$c" "$wantrc" yes show --store sqlite://s.db --env e --contract "$W/$c" "$P"
  grep -q '^## oss-verdict: ' "$W/new-r-$c.out" || fail "r-$c: stdout is not the verdict: $(head -c 200 "$W/new-r-$c.out")"
  case $c in *.md) wantn=1 ;; *) wantn=0 ;; esac
  n=$(grep -c 'contract source' "$W/new-r-$c.err" || true)
  [ "$n" = "$wantn" ] || fail "r-$c: stderr holds $n contract source lines, want $wantn"
  echo "$c: freeze, run, run --brief and show as the earlier CLI's (run: $(lines "$W/new-r-$c.out")+$(lines "$W/new-r-$c.err") lines)"
done
finish
