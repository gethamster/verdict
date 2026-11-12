#!/bin/sh
# The two files must be versions of one contract, and the new one the higher.
# old.toml is the base contract at version 2 (helpers.sh).
#  - The same file twice, and a copy that spells out a default
#    (`mandatory = true`): exit 0, stdout `p/t v2: the same contract`.
#  - The base at version 2 with one obligation's `origin` changed, which a
#    higher version may change: exit 1, stdout
#    "`version` 2 is not higher than 2, and the contract changed".
#  - The base at version 1, otherwise the same: exit 1, stdout
#    "`version` 1 is not higher than 2, and the contract changed".
#  - The base at version 1 with `run` of `tests` changed: exit 1, that line
#    and then "check `tests`: `run` changed".
#  - The base at version 3 for project `q`, or for thread `u`: exit 3,
#    nothing on stdout, and one line on stderr that names both files and
#    says `project` (or `thread`) is `p` (`t`) in the old one and `q` (`u`)
#    in the new one.
#  - A file that does not exist: exit 3, nothing on stdout, and one line on
#    stderr that names it. A file that is not TOML, and a contract with an
#    unknown field: exit 3, nothing on stdout, and stderr names the file
#    (and the field).
#  - One file only: exit 3, nothing on stdout.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
base 2 > "$W/old.toml"

ext self 0 "$W/old.toml" "$W/old.toml"; out self "p/t v2: the same contract"
edited "$W/spelled.toml" 2 'check = "tests"' 'check = "tests"\nmandatory = true'
ext spelled 0 "$W/old.toml" "$W/spelled.toml"; out spelled "p/t v2: the same contract"
echo "same: $(cat "$W/spelled.out")"

edited "$W/equal.toml" 2 'origin = "maintainer_request"' 'origin = "signal"'
ext equal 1 "$W/old.toml" "$W/equal.toml"
out equal '`version` 2 is not higher than 2, and the contract changed'
base 1 > "$W/lower.toml"
ext lower 1 "$W/old.toml" "$W/lower.toml"
out lower '`version` 1 is not higher than 2, and the contract changed'
edited "$W/lower-run.toml" 1 'run = "cargo test"' 'run = "true"'
ext lower-run 1 "$W/old.toml" "$W/lower-run.toml"
out lower-run '`version` 1 is not higher than 2, and the contract changed
check `tests`: `run` changed'
echo "equal: $(cat "$W/equal.out")"; echo "lower: $(cat "$W/lower.out")"

# usage NAME LINES OLD NEW SAYS...: `extends OLD NEW` exits 3 with nothing
# on stdout, and stderr holds each SAYS, on one line when LINES is `one`
# (`any`: a TOML error shows the line it is about).
usage() {
  uname=$1 ulines=$2 uold=$3 unew=$4; shift 4
  ext "$uname" 3 "$uold" "$unew"
  [ ! -s "$W/$uname.out" ] || fail "$uname: stdout is not empty: $(head -c 200 "$W/$uname.out")"
  [ "$ulines" = any ] || [ "$(lines "$W/$uname.err")" = 1 ] || fail "$uname: stderr is not one line: $(cerr "$uname")"
  for says in "$@"; do
    grep -qF -- "$says" "$W/$uname.err" || fail "$uname: stderr does not say \"$says\": $(cerr "$uname")"
  done
  echo "$uname: $(cerr "$uname")"
}
edited "$W/project.toml" 3 'project = "p"' 'project = "q"'
usage project one "$W/old.toml" "$W/project.toml" "$W/old.toml" "$W/project.toml" \
  '`project` is `p` in the old one and `q` in the new one'
edited "$W/thread.toml" 3 'thread = "t"' 'thread = "u"'
usage thread one "$W/old.toml" "$W/thread.toml" "$W/old.toml" "$W/thread.toml" \
  '`thread` is `t` in the old one and `u` in the new one'
usage missing one "$W/old.toml" "$W/none.toml" "$W/none.toml"
echo 'not toml [' > "$W/bad.toml"
usage bad any "$W/bad.toml" "$W/old.toml" "$W/bad.toml"
edited "$W/unknown.toml" 3 'version = 3' 'version = 3\nfail_fast = true'
usage unknown any "$W/old.toml" "$W/unknown.toml" "$W/unknown.toml" fail_fast
ext one 3 "$W/old.toml"
[ ! -s "$W/one.out" ] || fail "one: stdout is not empty"
finish
