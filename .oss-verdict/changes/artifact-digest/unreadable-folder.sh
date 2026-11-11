#!/bin/sh
# A folder that can't be read (a bind-mounted data folder, say) doesn't stop
# the run; it is named on the verdict.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "true"
printf 'data/*\n' > "$P/.gitignore"; mkdir -p "$P/data"; printf 'd' > "$P/data/x"
git -C "$P" add -A; git -C "$P" commit -qm c
chmod 000 "$P/data"
judge "$P"; JRC=$RC; L=$(limits); chmod 755 "$P/data"
[ "$JRC" = 0 ] || { echo "FAIL: refused (exit $JRC)"; exit 1; }
printf '%s' "$L" | grep -q 'data' || { echo "FAIL: the unreadable folder is not named: $L"; exit 1; }
echo "PASS"
