#!/bin/sh
# One fingerprint never stands for two sets of bytes: a fresh clone of a
# commit holding a CRLF blob under `text` must not be accepted under the same
# digest as a later commit holding the LF bytes.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "od -c f.txt | grep -q r"
printf 'ok\r\n' > "$P/f.txt"; git -C "$P" add -A; git -C "$P" commit -qm c1
echo 'f.txt text' > "$P/.gitattributes"; git -C "$P" add .gitattributes; git -C "$P" commit -qm c2
git clone -q "$P" "$W/a"; judge "$W/a"; A_RC=$RC; A_DG=$DG
git -C "$P" add --renormalize f.txt; git -C "$P" commit -qm c3
git clone -q "$P" "$W/b"; judge "$W/b"; B_DG=$DG
if [ "$A_RC" = 0 ] && [ "$A_DG" = "$B_DG" ]; then echo "FAIL: CRLF bytes were accepted under the LF commit's digest"; exit 1; fi
echo "PASS (A exit $A_RC)"
