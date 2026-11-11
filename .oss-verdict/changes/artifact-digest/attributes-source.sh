#!/bin/sh
# The rules that decide conversion are the tree's: a .gitattributes whose bytes
# on disk differ from its committed blob can't make one digest stand for two
# different sets of bytes.
. "$(dirname "$0")/setup.sh"
P="$W/origin"; mkproj "$P" "true"
printf 'ok\n' > "$P/f.txt"
RULES='.gitattributes working-tree-encoding=UTF-16LE\nf.txt text eol=crlf\n'
printf "$RULES" > "$P/.gitattributes"
git -C "$P" add -A >/dev/null 2>&1; git -C "$P" commit -qm c1
git clone -q "$P" "$W/fresh"
git clone -q "$P" "$W/agent"; printf "$RULES" > "$W/agent/.gitattributes"; printf 'ok\r\n' > "$W/agent/f.txt"
cmp -s "$W/fresh/f.txt" "$W/agent/f.txt" && { echo "FAIL: setup, the two copies hold the same bytes"; exit 1; }
judge "$W/fresh"; FRC=$RC; FDG=$DG
[ "$FRC" = 0 ] || [ "$FRC" = 3 ] || { echo "FAIL: the fresh clone got exit $FRC"; exit 1; }
judge "$W/agent"
LIM=$(printf '%s' "$OUT" | python3 -I -c 'import json,sys
try: print(len(json.load(sys.stdin).get("limitations") or []))
except Exception: print(0)')
if [ "$RC" = 0 ] && [ "$DG" = "$FDG" ] && [ "$LIM" = 0 ]; then
  echo "FAIL: different bytes accepted under the fresh clone's digest with no limitation"; exit 1
fi
echo "PASS"
