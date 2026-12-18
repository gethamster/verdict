#!/bin/sh
# Decomposed (NFD) names, as Finder writes them, are accepted, including ones
# git ignores.
. "$(dirname "$0")/setup.sh"
printf '.DS_Store\n*.pdf\n' > "$W/excludes"; git config --global core.excludesFile "$W/excludes"
P="$W/p"; mkproj "$P" "true"
python3 -I - "$P" <<'PY'
import os, sys, unicodedata
p = sys.argv[1]; n = lambda s: unicodedata.normalize("NFD", s)
d = os.path.join(p, n("Résumés")); os.makedirs(d)
open(os.path.join(d, "a.txt"), "w").write("a")
open(os.path.join(d, ".DS_Store"), "w").write("x")
open(os.path.join(p, n("résumé.pdf")), "w").write("pdf")
PY
git -C "$P" add -A; git -C "$P" commit -qm c
judge "$P"; [ "$RC" = 0 ] || { echo "FAIL: refused (exit $RC)"; exit 1; }
echo "PASS"
