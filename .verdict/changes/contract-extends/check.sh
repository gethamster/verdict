#!/bin/sh
# A new version that drops or changes a check does not extend the old one,
# and says which. old.toml is the base contract at version 1 (helpers.sh);
# each NEW is the base at version 2 with one change. For each,
# `extends old.toml NEW` exits 1 with nothing on stderr, and stdout is
# exactly the lines given:
#  - `run` of `tests` changed: "check `tests`: `run` changed";
#  - its `expect` changed: "check `tests`: `expect` changed"; removed:
#    "check `tests`: `expect` was removed";
#  - its listed file replaced by another, or `files` removed:
#    "check `tests`: no longer lists the file `a.sh`";
#  - one of its inputs dropped, or replaced by a file under it:
#    "check `tests`: its `inputs` no longer cover `PATH`";
#  - `inputs` declared on `lint`, which had none: "check `lint`: now
#    declares `inputs`, so its pass may be reused; it ran every time";
#  - `lint` renamed to `clippy`, in the check and in its obligation: two
#    lines, "obligation `clean`: `check` changed" and
#    "check `lint`: is missing".
# A check no obligation names is held to the same: with the unused check
# `spare` in both and its `run` changed, "check `spare`: `run` changed".
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
base 1 > "$W/old.toml"

refused run 'run = "cargo test"' 'run = "true"' 'check `tests`: `run` changed'
refused expect 'expect = "ok"' 'expect = "o"' 'check `tests`: `expect` changed'
refused no-expect 'expect = "ok"\n' '' 'check `tests`: `expect` was removed'
refused file 'files = ["a.sh"]' 'files = ["b.sh"]' 'check `tests`: no longer lists the file `a.sh`'
refused no-files 'files = ["a.sh"]\n' '' 'check `tests`: no longer lists the file `a.sh`'
refused input 'inputs = ["src/a", "Cargo.lock"]' 'inputs = ["src/a"]' 'check `tests`: its `inputs` no longer cover `Cargo.lock`'
refused narrower 'inputs = ["src/a", "Cargo.lock"]' 'inputs = ["src/a/x", "src/ab", "Cargo.lock"]' 'check `tests`: its `inputs` no longer cover `src/a`'
refused reusable 'run = "cargo clippy"' 'run = "cargo clippy"\ninputs = ["src"]' 'check `lint`: now declares `inputs`, so its pass may be reused; it ran every time'

edited "$W/renamed.toml" 2 'id = "lint"' 'id = "clippy"' 'check = "lint"' 'check = "clippy"'
ext renamed 1 "$W/old.toml" "$W/renamed.toml"
out renamed 'obligation `clean`: `check` changed
check `lint`: is missing'
echo "renamed: $(tr '\n' '|' < "$W/renamed.out")"

for v in 1 2; do
  edited "$W/spare$v.toml" "$v" '[[obligation]]' "[[check]]\\nid = \"spare\"\\nrun = \"echo $v\"\\n\\n[[obligation]]"
done
ext spare 1 "$W/spare1.toml" "$W/spare2.toml"
out spare 'check `spare`: `run` changed'
finish
