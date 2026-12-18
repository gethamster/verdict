#!/bin/sh
# A replace ref in a nested repository can't make changed files share a digest
# with the committed ones.
. "$(dirname "$0")/setup.sh"
O="$W/o"; mkproj "$O" "sh sub/test.sh"
S="$O/sub"; mkdir -p "$S"; git -C "$S" init -q
printf 'exit 1\n' > "$S/test.sh"; git -C "$S" add -A; git -C "$S" commit -qm bad; BAD=$(git -C "$S" rev-parse HEAD)
git -C "$O" add -A; git -C "$O" commit -qm c
cp -R "$O" "$W/committed"
printf 'exit 0\n' > "$S/test.sh"; git -C "$S" commit -qam good; GOOD=$(git -C "$S" rev-parse HEAD)
git -C "$S" reset -q --soft "$BAD"; git -C "$S" replace "$BAD" "$GOOD"
judge "$O"; A_RC=$RC; A_DG=$DG
judge "$W/committed"; C_DG=$DG
if [ "$A_RC" = 0 ] && [ "$A_DG" = "$C_DG" ]; then echo "FAIL: changed nested files share the committed digest"; exit 1; fi
echo "PASS"
