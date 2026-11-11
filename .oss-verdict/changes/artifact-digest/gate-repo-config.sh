#!/bin/sh
# A gate's show --commit runs nothing from the repository's own config and
# exports what a fresh clone writes, so that config can't pick the bytes.
. "$(dirname "$0")/setup.sh"
S="sqlite://$W/store.db"; MARK="$W/ran-filter"
P="$W/p"; mkproj "$P" "grep -q good x.txt"
echo good > "$P/x.txt"; echo "x.txt filter=evil" > "$P/.gitattributes"; git -C "$P" add -A; git -C "$P" commit -qm A
"$OV" freeze --store "$S" "$P" >/dev/null 2>&1
set +e
git clone -q "$P" "$W/ca"; "$OV" run --store "$S" --env ci -q "$W/ca" >/dev/null 2>&1; RA=$?
echo bad > "$P/x.txt"; git -C "$P" add -A; git -C "$P" commit -qm B; CB=$(git -C "$P" rev-parse HEAD)
git clone -q "$P" "$W/cb"; "$OV" run --store "$S" --env ci -q "$W/cb" >/dev/null 2>&1; RB=$?
git -C "$P" config filter.evil.smudge "sh -c 'touch $MARK; echo good'"
"$OV" show --store "$S" --env ci --commit "$CB" "$P" >/dev/null 2>&1; RG=$?
set -e
echo "CI on A: exit $RA; CI on B: exit $RB; gate on B: exit $RG"
[ "$RA" = 0 ] && [ "$RB" = 1 ] || { echo "FAIL: setup"; exit 1; }
[ -e "$MARK" ] && { echo "FAIL: the repository's own filter ran during the export"; exit 1; }
[ "$RG" = 0 ] && { echo "FAIL: the gate accepted B"; exit 1; }
echo "PASS"
