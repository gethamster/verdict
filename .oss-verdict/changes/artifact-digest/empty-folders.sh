#!/bin/sh
# Empty folders don't get ordinary work refused: an untracked empty folder in a
# dev checkout is accepted and named, and a check that creates an empty folder
# is not stopped.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "true"; printf 'x' > "$P/a.txt"; git -C "$P" add -A; git -C "$P" commit -qm c
git clone -q "$P" "$W/co"; mkdir "$W/co/notes"
judge "$W/co"; [ "$RC" = 0 ] || { echo "FAIL: an untracked empty folder got the run refused (exit $RC)"; exit 1; }
limits | grep -q 'notes' || { echo "FAIL: the untracked empty folder is not named: $(limits)"; exit 1; }
Q="$W/q"; mkproj "$Q" "mkdir emptyd"; printf 'x' > "$Q/a.txt"; git -C "$Q" add -A; git -C "$Q" commit -qm c
judge "$Q"; [ "$RC" = 0 ] || { echo "FAIL: a check that creates an empty folder was stopped (exit $RC)"; exit 1; }
echo "PASS"
