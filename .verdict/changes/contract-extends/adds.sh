#!/bin/sh
# A new version that only adds or tightens extends the old one. old.toml is
# the base contract at version 1 (helpers.sh); each NEW is the base at a
# higher version with the changes named. For each, `extends old.toml NEW`
# exits 0 with nothing on stderr and exactly one line on stdout:
#  - nothing else changed (version 2):
#    `p/t v2 extends v1: adds no obligation and no check`;
#  - two checks, `new` and `more`, and one obligation, `extra`, added
#    (version 5):
#    `p/t v5 extends v1: adds 1 obligation (extra) and 2 checks (new, more)`;
#  - only what describes changed (version 2): `origin`, `limitations` and
#    `decision_ref` on an obligation, `timeout_secs` on a check, and
#    `parallel`, `author` and `decision_refs` at the top: the first line
#    above again;
#  - tightened (version 2): the optional obligation made mandatory, an
#    `expect` on the check that had none, one more listed file, and `inputs`
#    that cover a folder above an old input and one more file: the line
#    starts as the first one and goes on `; tightened: ` with each of them
#    named by its id;
#  - `inputs` removed from the check that had some (version 2): the first
#    line and "; tightened: check `tests`: no longer declares `inputs`, so
#    it runs every time".
# `--format json` on the second prints one JSON object with `extends` true,
# `same` false, the versions 1 and 5, the added ids, nothing tightened and
# no reasons.
# The command needs no store: afterwards HOME, empty before, holds no file.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
base 1 > "$W/old.toml"
NONE="p/t v2 extends v1: adds no obligation and no check"

edited "$W/plain.toml" 2
ext plain 0 "$W/old.toml" "$W/plain.toml"; out plain "$NONE"
echo "plain: $(cat "$W/plain.out")"

edited "$W/more.toml" 5
cat >> "$W/more.toml" <<'TOML'

[[check]]
id = "new"
run = "true"

[[check]]
id = "more"
run = "true"

[[obligation]]
id = "extra"
claim = "c"
falsifier = "f"
check = "new"
TOML
ext more 0 "$W/old.toml" "$W/more.toml"
out more "p/t v5 extends v1: adds 1 obligation (extra) and 2 checks (new, more)"
echo "more: $(cat "$W/more.out")"

edited "$W/described.toml" 2 \
  'version = 2' 'version = 2\nparallel = true\nauthor = "someone"\ndecision_refs = ["d-1"]' \
  'origin = "maintainer_request"' 'origin = "signal"\nlimitations = "unit tests only"\ndecision_ref = "adr/1"' \
  'timeout_secs = 60' 'timeout_secs = 5'
ext described 0 "$W/old.toml" "$W/described.toml"; out described "$NONE"

edited "$W/tight.toml" 2 \
  'mandatory = false' 'mandatory = true' \
  'run = "cargo clippy"' 'run = "cargo clippy"\nexpect = "0 warnings"' \
  'files = ["a.sh"]' 'files = ["a.sh", "b.sh"]' \
  'inputs = ["src/a", "Cargo.lock"]' 'inputs = ["src/", "Cargo.lock", "build.rs"]'
ext tight 0 "$W/old.toml" "$W/tight.toml"
[ "$(lines "$W/tight.out")" = 1 ] || fail "tight: stdout is not one line: $(cat "$W/tight.out")"
grep -qF "$NONE; tightened: " "$W/tight.out" \
  || fail "tight: the line does not say what was tightened: $(cat "$W/tight.out")"
for says in 'obligation `clean`: is now mandatory' 'check `lint`: now has an `expect`' \
  'check `tests`: now lists the file `b.sh`' 'check `tests`: its `inputs` now cover `src/`' \
  'check `tests`: its `inputs` now cover `build.rs`'; do
  grep -qF "$says" "$W/tight.out" || fail "tight: the line does not say \"$says\": $(cat "$W/tight.out")"
done
echo "tight: $(cat "$W/tight.out")"

edited "$W/always.toml" 2 'inputs = ["src/a", "Cargo.lock"]\n' ''
ext always 0 "$W/old.toml" "$W/always.toml"
out always "$NONE; tightened: check \`tests\`: no longer declares \`inputs\`, so it runs every time"

ext json 0 "$W/old.toml" "$W/more.toml" --format json
got=$(python3 -I -c 'import json, sys
j = json.load(open(sys.argv[1]))
print(j["extends"], j["same"], j["project"], j["thread"], j["old_version"], j["new_version"],
      ",".join(j["added_obligations"]), ",".join(j["added_checks"]), len(j["tightened"]), len(j["reasons"]))' "$W/json.out" 2>&1 || true)
[ "$got" = "True False p t 1 5 extra new,more 0 0" ] || fail "json: got [$got]: $(head -c 300 "$W/json.out")"
echo "json: $got"

left=$(find "$HOME" -type f | wc -l | tr -d ' ')
[ "$left" = 0 ] || fail "HOME holds $left files after the commands: $(find "$HOME" -type f | head -n 3 | tr '\n' ' ')"
finish
