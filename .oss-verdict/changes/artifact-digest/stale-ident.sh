#!/bin/sh
# An ordinary edit to a file under ident, which leaves its expanded $Id$ stale,
# is accepted.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "true"
printf 'g.txt ident\n' > "$P/.gitattributes"; printf 'v=$Id$\nx\n' > "$P/g.txt"
git -C "$P" add -A; git -C "$P" commit -qm c
git clone -q "$P" "$W/co"; grep -q 'Id: ' "$W/co/g.txt" || { echo "FAIL: setup: not expanded"; exit 1; }
printf 'y\n' >> "$W/co/g.txt"
judge "$W/co"; [ "$RC" = 0 ] || { echo "FAIL: refused (exit $RC)"; exit 1; }
echo "PASS"
