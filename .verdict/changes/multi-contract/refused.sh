#!/bin/sh
# One bad document refuses the whole command, before anything is frozen or
# judged. Project r (one file, committed) and, outside it, good.md (thread
# good, check `true`) and documents made from a contract text T (thread
# bad, check `true`):
#  - none.md: prose only;
#  - two.md: T in two contract blocks;
#  - open.md: a contract block holding T that no "```" line closes;
#  - gone.md: no such file.
# For each bad document, with good.md before it and with good.md after it,
# `freeze`, `run -q` and `show` exit 3, and stderr is one line that holds
# the bad document's path and says the problem ("no contract", "2 ", "not
# closed", "cannot read"). Afterwards the store holds no contract.
# Then good.md is frozen alone on a second store (exit 0), and `run -q` with
# good.md and each bad document exits 3 there; that store then holds no
# attempt and no verdict.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; commit "$P"
block() { printf '```toml oss-verdict-contract\n'; cat "$1"; printf '```\n'; }
check a true | mk "$W" good.toml good
{ printf '# Good\n\n'; block "$W/good.toml"; } > "$W/good.md"
check a true | mk "$W" x.toml bad
printf '# Scope\n\nNothing here.\n' > "$W/none.md"
{ printf '# Scope\n\n'; block "$W/x.toml"; printf '\nAgain:\n\n'; block "$W/x.toml"; } > "$W/two.md"
{ printf '# Scope\n\n```toml oss-verdict-contract\n'; cat "$W/x.toml"; printf '\nThe end.\n'; } > "$W/open.md"
DB="$W/s.db"; ST="sqlite://$DB"; DB2="$W/t.db"; ST2="sqlite://$DB2"

# refused NAME STORE DOC SAYS CMD...: CMD on STORE exits 3 with one line on
# stderr that names DOC and holds SAYS.
refused() {
  rname=$1 rstore=$2 rdoc=$3 rsays=$4; shift 4
  cli "$rname" "$OV" "$@" --store "$rstore" "$P"; want "$rname" 3
  [ "$(lines "$W/$rname.err")" = 1 ] || fail "$rname: stderr is not one line: $(cerr "$rname")"
  grep -qF "$rdoc" "$W/$rname.err" || fail "$rname: stderr does not name $rdoc: $(cerr "$rname")"
  grep -qF "$rsays" "$W/$rname.err" || fail "$rname: stderr does not say \"$rsays\": $(cerr "$rname")"
}
# bad NAME SAYS: $W/NAME.md refuses each command, after good.md and before it.
bad() {
  for cmd in freeze run show; do
    case $cmd in run) q=-q ;; *) q="" ;; esac
    # $q is empty or one word.
    refused "$1-$cmd-last" "$ST" "$W/$1.md" "$2" "$cmd" $q --contract "$W/good.md" --contract "$W/$1.md"
    refused "$1-$cmd-first" "$ST" "$W/$1.md" "$2" "$cmd" $q --contract "$W/$1.md" --contract "$W/good.md"
  done
  echo "$1: $(cerr "$1-freeze-last")"
}
bad none "no contract"
bad two "2 "
bad open "not closed"
bad gone "cannot read"
if [ -f "$DB" ]; then
  [ "$(rows "$DB" eval_contracts)" = 0 ] || fail "the store holds $(rows "$DB" eval_contracts) contracts, want 0"
fi

cli g "$OV" freeze --store "$ST2" --contract "$W/good.md" "$P"; want g 0
for n in none two open gone; do
  cli "j-$n" "$OV" run -q --store "$ST2" --contract "$W/good.md" --contract "$W/$n.md" "$P"; want "j-$n" 3
done
[ "$(rows "$DB2" attempts)" = 0 ] || fail "the second store holds $(rows "$DB2" attempts) attempts, want 0"
[ "$(verdicts "$DB2")" = 0 ] || fail "the second store holds $(verdicts "$DB2") verdicts, want 0"
finish
