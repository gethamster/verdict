#!/bin/sh
# A fresh clone of a repository with paths that differ only in case (README and
# readme) is accepted.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "true"; git -C "$P" add -A
A=$(printf 'one\n' | git -C "$P" hash-object -w --stdin); B=$(printf 'two\n' | git -C "$P" hash-object -w --stdin)
git -C "$P" update-index --add --cacheinfo "100644,$A,README" --cacheinfo "100644,$B,readme"
git -C "$P" commit -qm c
git clone -q "$P" "$W/co" 2>/dev/null
judge "$W/co"; [ "$RC" = 0 ] || { echo "FAIL: refused (exit $RC)"; exit 1; }
echo "PASS"
