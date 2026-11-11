#!/bin/sh
# A clean checkout with an executable, a symlink, a clean nested repository and
# a tracked ignored file is accepted, and a gate's `show --commit HEAD` finds
# that verdict, in the repository and in a bare clone.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "./run.sh"
printf '#!/bin/sh\nexit 0\n' > "$P/run.sh"; chmod +x "$P/run.sh"; ln -s run.sh "$P/link.sh"
printf 'kept.log\n' > "$P/.gitignore"; printf 'x' > "$P/kept.log"; git -C "$P" add -f kept.log
git -C "$P" add -A; git -C "$P" commit -qm c
git clone -q "$P" "$W/co"; git clone -q --bare "$P" "$W/bare.git"
judge "$W/co"; [ "$RC" = 0 ] || { echo "FAIL: a normal clean checkout was not accepted"; exit 1; }
gate "$W/co" "$W/co" || { echo "FAIL: the gate did not find the clean checkout's verdict"; exit 1; }
gate "$W/co" "$W/bare.git" || { echo "FAIL: the gate on a bare clone did not find the verdict"; exit 1; }
echo "PASS"
