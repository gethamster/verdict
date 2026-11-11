#!/bin/sh
# An obligation's `limitations` may be one string or a list of strings. On
# SQLite stores. Contracts for the same project and thread, alike but for
# that field:
#  - `limitations = "x one; y two"` and `limitations = ["x one", "y two"]`
#    both freeze (exit 0), to the same digest (a list is its strings joined
#    with "; ").
#  - `limitations = [1]` and `limitations = ["x", ""]`: freeze exits 3, and
#    stderr holds "limitations".
#  - A run of the list contract accepts, and `show --format in-toto`
#    (which carries the contract's obligations) holds "x one; y two".
. "$(dirname "$0")/../../lib/lib.sh"
digest() { frozen "$1"; }
# one DIR LIMITATIONS: a contract whose obligation has limitations = LIMITATIONS (TOML).
one() {
  mkdir -p "$1"; echo 0 > "$1/f"
  cat <<EOT | mk "$1" .oss-verdict/contract.toml main
[[check]]
id = "a"
run = "true"

[[obligation]]
id = "a"
claim = "a passes"
falsifier = "a fails"
check = "a"
kind = "outcome"
origin = "maintainer_request"
limitations = $2

EOT
  commit "$1"
}
one "$W/str" '"x one; y two"'
one "$W/list" '["x one", "y two"]'
cli fs "$OV" freeze --store "sqlite://$W/s.db" "$W/str"; want fs 0
cli fl "$OV" freeze --store "sqlite://$W/l.db" "$W/list"; want fl 0
echo "string: $(digest fs) list: $(digest fl)"
[ -n "$(digest fl)" ] && [ "$(digest fs)" = "$(digest fl)" ] || fail "a list of limitations freezes to $(digest fl), the joined string to $(digest fs)"
i=0
for bad in '[1]' '["x", ""]'; do
  i=$((i + 1)); one "$W/bad$i" "$bad"
  cli "b$i" "$OV" freeze --store "sqlite://$W/b$i.db" "$W/bad$i"; want "b$i" 3
  grep -q 'limitations' "$W/b$i.err" || fail "b$i: stderr does not name limitations: $(cerr "b$i")"
done
cli r "$OV" run -q --store "sqlite://$W/l.db" "$W/list"; want r 0
cli s "$OV" show --store "sqlite://$W/l.db" --format in-toto "$W/list"; want s 0
grep -q 'x one; y two' "$W/s.out" || fail "show --format in-toto does not hold the joined limitations"
finish
