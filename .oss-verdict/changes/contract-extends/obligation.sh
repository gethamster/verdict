#!/bin/sh
# A new version that drops or changes an obligation does not extend the old
# one, and says which. old.toml is the base contract at version 1
# (helpers.sh); each NEW is the base at version 2 with one change. For each,
# `extends old.toml NEW` exits 1 with nothing on stderr, and stdout is
# exactly the lines given:
#  - `claim`, `falsifier`, `kind`, `acceptance_rule`, `applicability`,
#    `scope` or `required_coverage` of `pass` changed:
#    "obligation `pass`: `FIELD` changed";
#  - `pass` proved by the other check: "obligation `pass`: `check` changed";
#  - `pass` made optional (and `clean` mandatory, since a contract needs one
#    mandatory obligation): "obligation `pass`: is no longer mandatory";
#  - `clean` renamed to `tidy`, and `clean` removed:
#    "obligation `clean`: is missing";
#  - two changes at once: two lines, in the old contract's order.
# `--format json` on the last prints `extends` false and the two reasons,
# each with `on` "obligation", its `id` and `what`.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
base 1 > "$W/old.toml"

refused claim 'claim = "The tests pass."' 'claim = "Most tests pass."' 'obligation `pass`: `claim` changed'
refused falsifier 'falsifier = "a test fails"' 'falsifier = "every test fails"' 'obligation `pass`: `falsifier` changed'
refused check 'check = "tests"' 'check = "lint"' 'obligation `pass`: `check` changed'
for f in kind:security acceptance_rule:mostly applicability:on-linux scope:server required_coverage:some; do
  refused "${f%%:*}" 'check = "tests"' "check = \"tests\"\\n${f%%:*} = \"${f#*:}\"" "obligation \`pass\`: \`${f%%:*}\` changed"
done

edited "$W/optional.toml" 2 'mandatory = false' 'mandatory = true' 'check = "tests"' 'check = "tests"\nmandatory = false'
ext optional 1 "$W/old.toml" "$W/optional.toml"
out optional 'obligation `pass`: is no longer mandatory'
echo "optional: $(cat "$W/optional.out")"

refused renamed 'id = "clean"' 'id = "tidy"' 'obligation `clean`: is missing'
refused removed '[[obligation]]\nid = "clean"\nclaim = "No lint."\nfalsifier = "a lint"\ncheck = "lint"\nmandatory = false\n' '' 'obligation `clean`: is missing'

edited "$W/two.toml" 2 'claim = "The tests pass."' 'claim = "x"' 'id = "clean"' 'id = "tidy"'
ext two 1 "$W/old.toml" "$W/two.toml"
out two 'obligation `pass`: `claim` changed
obligation `clean`: is missing'
ext json 1 "$W/old.toml" "$W/two.toml" --format json
got=$(python3 -I -c 'import json, sys
j = json.load(open(sys.argv[1]))
print(j["extends"], j["same"], ";".join("%s|%s|%s" % (r["on"], r["id"], r["what"]) for r in j["reasons"]))' "$W/json.out" 2>&1 || true)
[ "$got" = 'False False obligation|pass|`claim` changed;obligation|clean|is missing' ] || fail "json: got [$got]: $(head -c 300 "$W/json.out")"
echo "json: $got"
finish
