#!/bin/sh
# The files a check lists are frozen with the contract, and a run refuses
# when one differs. On one SQLite store. Project x, a git repository:
# scripts/s.sh appends a line to a counter file outside the judged files
# and exits 0; the contract's check a runs `sh scripts/s.sh` and lists
# files = ["scripts/s.sh"] (paths relative to the project folder).
#  - freeze, then r1 `run`: exit 0; s.sh ran once.
#  - s.sh gains a comment line (committed): r2 exits 3, its stderr names
#    scripts/s.sh, s.sh did not run again, and no second verdict is stored.
#  - s.sh deleted (committed): r3 exits 3 naming it, nothing stored.
#  - s.sh restored with the comment, the contract's version bumped to 2 and
#    frozen: r4 exits 0 and s.sh ran again.
#  - A contract listing a file that does not exist, one listing "../s.sh"
#    and one listing an absolute path: each `freeze` exits 3.
#  - A fixed contract with no `files` freezes to the digest the CLI at
#    b16e210, before `files` existed, froze it to (MAIN below).
. "$(dirname "$0")/../../lib/lib.sh"
MAIN=sha256:4b67d966b3173a8b401eace752926dcb63115001aa6dd6acccdfad1220f22de8
N="$W/s-runs"; : > "$N"
X="$W/x"; mkdir -p "$X/scripts"
printf 'echo x >> %s\n' "$N" > "$X/scripts/s.sh"
checkf a 'sh scripts/s.sh' '["scripts/s.sh"]' | mk "$X" .oss-verdict/contract.toml main
commit "$X"
DB="$W/s.db"; ST="sqlite://$DB"
cli f "$OV" freeze --store "$ST" "$X"
[ "$RC" = 0 ] || { echo "FAIL: freeze with files: exit $RC $(cerr f)"; exit 1; }
cli r1 "$OV" run -q --store "$ST" "$X"; want r1 0
[ "$(lines "$N")" = 1 ] || fail "r1: s.sh ran $(lines "$N") times, want 1"

echo '# a comment' >> "$X/scripts/s.sh"; recommit "$X" edit
cli r2 "$OV" run -q --store "$ST" "$X"; want r2 3
grep -q 'scripts/s.sh' "$W/r2.err" || fail "r2: stderr does not name scripts/s.sh: $(cerr r2)"
[ "$(lines "$N")" = 1 ] || fail "r2 ran s.sh"
[ "$(verdicts "$DB")" = 1 ] || fail "after r2 the store holds $(verdicts "$DB") verdicts, want 1"

cp "$X/scripts/s.sh" "$W/s.keep"; git -C "$X" rm -q scripts/s.sh; git -C "$X" commit -qm gone
cli r3 "$OV" run -q --store "$ST" "$X"; want r3 3
grep -q 'scripts/s.sh' "$W/r3.err" || fail "r3: stderr does not name scripts/s.sh"
[ "$(verdicts "$DB")" = 1 ] || fail "after r3 the store holds $(verdicts "$DB") verdicts, want 1"

mkdir -p "$X/scripts"; cp "$W/s.keep" "$X/scripts/s.sh"
VERSION=2; checkf a 'sh scripts/s.sh' '["scripts/s.sh"]' | mk "$X" .oss-verdict/contract.toml main; VERSION=1
recommit "$X" v2
cli f2 "$OV" freeze --store "$ST" "$X"; want f2 0
cli r4 "$OV" run -q --store "$ST" "$X"; want r4 0
[ "$(lines "$N")" = 2 ] || fail "r4: s.sh ran $(lines "$N") times in all, want 2"

i=0
for bad in '["scripts/none.sh"]' '["../s.sh"]' "[\"$W/s.keep\"]"; do
  i=$((i + 1)); B="$W/bad$i"; mkdir -p "$B"
  checkf a true "$bad" | mk "$B" .oss-verdict/contract.toml "bad$i"; commit "$B"
  cli "b$i" "$OV" freeze --store "$ST" "$B"; want "b$i" 3
done

P="$W/plain"; mkdir -p "$P"; check a true | mk "$P" .oss-verdict/contract.toml plain; commit "$P"
cli pn "$OV" freeze --store "sqlite://$W/n.db" "$P"; want pn 0
dn=$(frozen pn)
echo "no files: $dn, want $MAIN"
[ "$dn" = "$MAIN" ] || fail "a contract without files freezes to $dn, want $MAIN"
finish
