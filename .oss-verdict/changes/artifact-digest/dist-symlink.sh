#!/bin/sh
# A check that replaces a tracked symlink (dist -> shared, with dist/ ignored)
# with a real folder of build output stops the run, as on main.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "rm dist; mkdir dist; echo x > dist/bundle.js"
mkdir "$P/shared"; printf 's' > "$P/shared/s.js"; ln -s shared "$P/dist"; printf 'dist/\n' > "$P/.gitignore"
git -C "$P" add -A; git -C "$P" commit -qm c
git -C "$P" ls-files | grep -qx dist || { echo "FAIL: setup, dist is not tracked"; exit 1; }
judge "$P"; [ "$RC" = 3 ] || { echo "FAIL: the run was not stopped (exit $RC)"; exit 1; }
echo "PASS"
