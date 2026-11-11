#!/bin/sh
# A check's `inputs` are frozen with the contract. On SQLite stores.
#  - A fixed contract without `inputs` freezes to the digest the CLI at
#    68b8419, before `inputs` existed, froze it to (MAIN below).
#  - The same contract with `inputs` on a check freezes to another digest.
#  - `inputs` edited in a frozen contract without a version bump: `run`
#    exits 3 and no check runs.
#  - `freeze` exits 3 for inputs that are absolute, hold `..`, are an empty
#    string, or are not an array of strings.
#  - An input that names nothing in the project yet freezes (exit 0): the
#    contract is written before the work.
. "$(dirname "$0")/../../lib/lib.sh"
MAIN=sha256:613c4b50a6c4044f288673b26f4570c685288f42076e1817db23942c3abe095e
digest() { frozen "$1"; }

P="$W/plain"; mkdir -p "$P/a"; echo 0 > "$P/a/x"
checki c true | mk "$P" .oss-verdict/contract.toml plain; commit "$P"
cli pn "$OV" freeze --store "sqlite://$W/n.db" "$P"; want pn 0
echo "no inputs: $(digest pn), want $MAIN"
[ "$(digest pn)" = "$MAIN" ] || fail "a contract without inputs freezes to $(digest pn), want $MAIN"

L="$W/log"; : > "$L"
I="$W/with"; mkdir -p "$I/a"; echo 0 > "$I/a/x"
checki c "echo c >> $L" '["a"]' | mk "$I" .oss-verdict/contract.toml plain; commit "$I"
DB="$W/i.db"; ST="sqlite://$DB"
cli wi "$OV" freeze --store "$ST" "$I"; want wi 0
[ -n "$(digest wi)" ] && [ "$(digest wi)" != "$(digest pn)" ] || fail "inputs do not change the contract's digest ($(digest wi))"
checki c "echo c >> $L" '["a", "b"]' | mk "$I" .oss-verdict/contract.toml plain; recommit "$I" edited
cli we "$OV" run -q --store "$ST" "$I"; want we 3
[ ! -s "$L" ] || fail "a check ran with inputs edited after the freeze"

i=0
for bad in "[\"$W/with/a\"]" '["../a"]' '["a/../../x"]' '[""]' '"a"' '[1]'; do
  i=$((i + 1)); B="$W/bad$i"; mkdir -p "$B/a"; echo 0 > "$B/a/x"
  checki c true "$bad" | mk "$B" .oss-verdict/contract.toml "bad$i"; commit "$B"
  cli "b$i" "$OV" freeze --store "$ST" "$B"; want "b$i" 3
done

Y="$W/yet"; mkdir -p "$Y"; echo 0 > "$Y/f"
checki c true '["not/here/yet"]' | mk "$Y" .oss-verdict/contract.toml yet; commit "$Y"
cli y "$OV" freeze --store "$ST" "$Y"; want y 0
cli yr "$OV" run -q --store "$ST" "$Y"; want yr 0
finish
