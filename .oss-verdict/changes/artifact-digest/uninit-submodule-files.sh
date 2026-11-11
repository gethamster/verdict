#!/bin/sh
# Files inside the folder of a submodule that isn't checked out (git status is
# clean) are accepted.
. "$(dirname "$0")/setup.sh"
git config --global protocol.file.allow always
S="$W/s"; mkdir -p "$S"; git -C "$S" init -q; printf 'x' > "$S/s.txt"; git -C "$S" add -A; git -C "$S" commit -qm s
P="$W/p"; mkproj "$P" "true"; git -C "$P" submodule -q add "$S" sub; git -C "$P" add -A; git -C "$P" commit -qm c
git clone -q "$P" "$W/plain"; mkdir -p "$W/plain/sub/build"; printf 'o' > "$W/plain/sub/build/o"
[ -z "$(git -C "$W/plain" status --porcelain)" ] || { echo "FAIL: setup: git sees a change"; exit 1; }
judge "$W/plain"; [ "$RC" = 0 ] || { echo "FAIL: refused (exit $RC)"; exit 1; }
echo "PASS"
