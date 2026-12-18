#!/bin/sh
# A Windows developer (core.autocrlf=true) whose editor saves CRLF in a repo
# pinned to LF (* text=auto eol=lf) is accepted, before and after committing.
. "$(dirname "$0")/setup.sh"
git config --global core.autocrlf true
P="$W/p"; mkproj "$P" "true"
printf '* text=auto eol=lf\n' > "$P/.gitattributes"; printf 'a\nb\n' > "$P/index.js"
git -C "$P" add -A; git -C "$P" commit -qm c
git clone -q "$P" "$W/co"; printf 'a\r\nb\r\nc\r\n' > "$W/co/index.js"
judge "$W/co"; [ "$RC" = 0 ] || { echo "FAIL: refused before commit (exit $RC)"; exit 1; }
git -C "$W/co" add -A; git -C "$W/co" commit -qm edit
judge "$W/co"; [ "$RC" = 0 ] || { echo "FAIL: refused after commit (exit $RC)"; exit 1; }
echo "PASS"
