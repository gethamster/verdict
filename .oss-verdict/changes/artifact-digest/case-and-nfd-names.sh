#!/bin/sh
# On a case-insensitive filesystem, a case-only rename that git sees as
# clean is accepted, and so is a decomposed (NFD) name git stores composed.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "true"
printf 'r' > "$P/README.md"; mkdir -p "$P/Src"; printf 'a' > "$P/Src/a.txt"
python3 -I -c 'import sys,unicodedata; open(sys.argv[1]+"/"+unicodedata.normalize("NFD","café.txt"),"w").write("c")' "$P"
git -C "$P" add -A; git -C "$P" commit -qm c
if [ -e "$P/readme.md" ]; then
  mv "$P/README.md" "$P/tmp.md"; mv "$P/tmp.md" "$P/Readme.md"
  mv "$P/Src" "$P/tmpdir"; mv "$P/tmpdir" "$P/src"
fi
[ -z "$(git -C "$P" status --porcelain)" ] || { echo "FAIL: setup: git sees changes"; git -C "$P" status --porcelain; exit 1; }
judge "$P"
[ "$RC" = 0 ] || { echo "FAIL: a checkout git sees as clean was refused (exit $RC)"; exit 1; }
echo "PASS"
