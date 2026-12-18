#!/bin/sh
# A document without exactly one closed contract block is refused. Project r
# (one file, committed) and, outside it, documents made from a contract text
# T whose check is `true`:
#  - none.md: prose only;
#  - plain.md: T in a plain "```toml" block;
#  - two.md: T in two contract blocks;
#  - open.md: a contract block holding T that no "```" line closes.
# For each, `freeze`, `run -q` and `show` with `--contract` exit 3, and
# stderr is one line that holds the document's path and says the problem
# ("no contract", "2 ", "not closed"). Afterwards the store holds no
# contract.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; commit "$P"
check a true | mk "$W" x.toml main
block() { printf '```toml oss-verdict-contract\n'; cat "$W/x.toml"; printf '```\n'; }
printf '# Scope\n\nNothing here.\n' > "$W/none.md"
{ printf '# Scope\n\n```toml\n'; cat "$W/x.toml"; printf '```\n'; } > "$W/plain.md"
{ printf '# Scope\n\n'; block; printf '\nAgain:\n\n'; block; } > "$W/two.md"
{ printf '# Scope\n\n```toml oss-verdict-contract\n'; cat "$W/x.toml"; printf '\nThe end.\n'; } > "$W/open.md"
DB="$W/s.db"; ST="sqlite://$DB"

# refused NAME DOC SAYS CMD...: CMD with --contract DOC exits 3 with one
# line on stderr that names DOC and holds SAYS.
refused() {
  rname=$1 rdoc=$2 rsays=$3; shift 3
  cli "$rname" "$OV" "$@" --store "$ST" --contract "$rdoc" "$P"; want "$rname" 3
  [ "$(lines "$W/$rname.err")" = 1 ] || fail "$rname: stderr is not one line: $(cerr "$rname")"
  grep -qF "$rdoc" "$W/$rname.err" || fail "$rname: stderr does not name $rdoc: $(cerr "$rname")"
  grep -qF "$rsays" "$W/$rname.err" || fail "$rname: stderr does not say \"$rsays\": $(cerr "$rname")"
}
for case in "none:no contract" "plain:no contract" "two:2 " "open:not closed"; do
  n=${case%%:*}; says=${case#*:}
  refused "$n-freeze" "$W/$n.md" "$says" freeze
  refused "$n-run" "$W/$n.md" "$says" run -q
  refused "$n-show" "$W/$n.md" "$says" show
  echo "$n: $(cerr "$n-freeze")"
done
if [ -f "$DB" ]; then
  [ "$(rows "$DB" contracts)" = 0 ] || fail "the store holds $(rows "$DB" contracts) contracts, want 0"
fi
finish
