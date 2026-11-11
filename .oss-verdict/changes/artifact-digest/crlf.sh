#!/bin/sh
# A normal CRLF checkout under core.autocrlf=true set outside the repository is
# accepted, and `show --commit HEAD` on the same machine finds that verdict.
. "$(dirname "$0")/setup.sh"
git config --global core.autocrlf true
P="$W/p"; mkproj "$P" "true"
printf 'a\nb\n' > "$P/t.txt"; git -C "$P" add -A; git -C "$P" commit -qm c
git clone -q "$P" "$W/co"
od -c "$W/co/t.txt" | grep -q '\\r' || { echo "FAIL: setup: the checkout has no CRLF"; exit 1; }
judge "$W/co"; [ "$RC" = 0 ] || { echo "FAIL: a normal CRLF checkout was not accepted"; exit 1; }
gate "$W/co" "$W/co" || { echo "FAIL: the gate did not find the CRLF checkout's verdict"; exit 1; }
echo "PASS"
