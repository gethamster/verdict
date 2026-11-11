#!/bin/sh
# A submodule that was not checked out is named as a limitation, since the
# checks never saw its files.
. "$(dirname "$0")/setup.sh"
git config --global protocol.file.allow always
S="$W/s"; mkdir -p "$S"; git -C "$S" init -q; printf 'x' > "$S/s.txt"; git -C "$S" add -A; git -C "$S" commit -qm s
P="$W/p"; mkproj "$P" "true"; git -C "$P" submodule -q add "$S" sub; git -C "$P" add -A; git -C "$P" commit -qm c
git clone -q "$P" "$W/plain"
[ -e "$W/plain/sub/s.txt" ] && { echo "FAIL: setup: the submodule was checked out"; exit 1; }
judge "$W/plain"
printf '%s' "$OUT" | grep -A3 '"limitations"' | grep -q 'sub' || { echo "FAIL: the unchecked-out submodule is not named (exit $RC)"; exit 1; }
echo "PASS"
