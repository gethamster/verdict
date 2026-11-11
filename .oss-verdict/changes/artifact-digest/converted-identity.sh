#!/bin/sh
# One digest never stands for bytes a checkout wouldn't write: a file left in
# blob form where its attributes convert on checkout (eol=crlf, ident) is not
# accepted under the clean clone's digest with no limitation.
. "$(dirname "$0")/setup.sh"
P="$W/origin"; mkproj "$P" "true"
printf 'f.txt text eol=crlf\ng.txt ident\n' > "$P/.gitattributes"
printf 'ok\n' > "$P/f.txt"; printf 'v=$Id$\n' > "$P/g.txt"
git -C "$P" add -A; git -C "$P" commit -qm c1
git clone -q "$P" "$W/fresh"
git clone -q "$P" "$W/agent"; printf 'ok\n' > "$W/agent/f.txt"; printf 'v=$Id$\n' > "$W/agent/g.txt"
cmp -s "$W/fresh/f.txt" "$W/agent/f.txt" && { echo "FAIL: setup, the two copies hold the same bytes"; exit 1; }
judge "$W/fresh"; FRC=$RC; FDG=$DG
[ "$FRC" = 0 ] || { echo "FAIL: the fresh clone was refused (exit $FRC)"; exit 1; }
judge "$W/agent"
LIM=$(printf '%s' "$OUT" | python3 -I -c 'import json,sys
try: print(len(json.load(sys.stdin).get("limitations") or []))
except Exception: print(0)')
if [ "$RC" = 0 ] && [ "$DG" = "$FDG" ] && [ "$LIM" = 0 ]; then
  echo "FAIL: blob-form bytes accepted under the fresh clone's digest with no limitation"; exit 1
fi
echo "PASS"
