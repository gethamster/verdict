#!/bin/sh
# Either file may be a Markdown document that holds the contract in its one
# "```toml oss-verdict-contract" block. old.md holds the base contract at
# version 1 (helpers.sh) between prose and a plain "```toml" block; new.md
# holds the base at version 2 with one more check and obligation; worse.md
# holds the base at version 2 with `run` of `tests` changed.
#  - `extends old.md new.md`, `extends old.toml new.md` and
#    `extends old.md new.toml` (the .toml files hold the blocks' text): each
#    exits 0 with the same line,
#    `p/t v2 extends v1: adds 1 obligation (extra) and 1 check (new)`.
#  - `extends old.md worse.md`: exit 1, stdout "check `tests`: `run` changed".
#  - `extends old.md old.md`: exit 0, `p/t v1: the same contract`.
#  - A document with no contract block, with two, and with one that is never
#    closed, as OLD and as NEW: exit 3, nothing on stdout, and one line on
#    stderr that names the document and says the problem ("no contract",
#    "2 ", "not closed").
#  - No command prints a contract source line.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
# doc FILE TOML: FILE is a document holding TOML's text in a contract block.
doc() {
  { printf '# Scope\n\nWhat is built.\n\n```toml\nversion = 9\n```\n\n```toml oss-verdict-contract\n'
    cat "$2"; printf '```\n\nThe end.\n'; } > "$1"
}
base 1 > "$W/old.toml"; doc "$W/old.md" "$W/old.toml"
edited "$W/new.toml" 2
cat >> "$W/new.toml" <<'TOML'

[[check]]
id = "new"
run = "true"

[[obligation]]
id = "extra"
claim = "c"
falsifier = "f"
check = "new"
TOML
doc "$W/new.md" "$W/new.toml"
edited "$W/worse.toml" 2 'run = "cargo test"' 'run = "true"'; doc "$W/worse.md" "$W/worse.toml"

LINE="p/t v2 extends v1: adds 1 obligation (extra) and 1 check (new)"
ext md-md 0 "$W/old.md" "$W/new.md"; out md-md "$LINE"
ext toml-md 0 "$W/old.toml" "$W/new.md"; out toml-md "$LINE"
ext md-toml 0 "$W/old.md" "$W/new.toml"; out md-toml "$LINE"
echo "md-md: $(cat "$W/md-md.out")"
ext worse 1 "$W/old.md" "$W/worse.md"; out worse 'check `tests`: `run` changed'
echo "worse: $(cat "$W/worse.out")"
ext same 0 "$W/old.md" "$W/old.md"; out same "p/t v1: the same contract"

block() { printf '```toml oss-verdict-contract\n'; cat "$W/new.toml"; printf '```\n'; }
printf '# Scope\n\nNothing here.\n' > "$W/none.md"
{ printf '# Scope\n\n'; block; printf '\nAgain:\n\n'; block; } > "$W/two.md"
{ printf '# Scope\n\n```toml oss-verdict-contract\n'; cat "$W/new.toml"; printf '\nThe end.\n'; } > "$W/open.md"
for case in "none:no contract" "two:2 " "open:not closed"; do
  n=${case%%:*}; says=${case#*:}
  for side in old new; do
    case $side in old) set -- "$W/$n.md" "$W/new.md" ;; new) set -- "$W/old.md" "$W/$n.md" ;; esac
    ext "$n-$side" 3 "$@"
    [ ! -s "$W/$n-$side.out" ] || fail "$n-$side: stdout is not empty"
    [ "$(lines "$W/$n-$side.err")" = 1 ] || fail "$n-$side: stderr is not one line: $(cerr "$n-$side")"
    grep -qF "$W/$n.md" "$W/$n-$side.err" || fail "$n-$side: stderr does not name the document: $(cerr "$n-$side")"
    grep -qF "$says" "$W/$n-$side.err" || fail "$n-$side: stderr does not say \"$says\": $(cerr "$n-$side")"
  done
  echo "$n: $(cerr "$n-new")"
done
if grep -l "contract source" "$W"/*.out "$W"/*.err >/dev/null 2>&1; then fail "a contract source line was printed"; fi
finish
