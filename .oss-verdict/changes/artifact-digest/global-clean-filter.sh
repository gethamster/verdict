#!/bin/sh
# A clean filter in the user's global config (as nbstripout --global installs)
# doesn't get the files refused.
. "$(dirname "$0")/setup.sh"
git config --global filter.strip.clean "sed s/OUT//"; git config --global filter.strip.smudge cat
P="$W/p"; mkproj "$P" "true"
printf '*.nb filter=strip\n' > "$P/.gitattributes"; printf 'cell\n' > "$P/a.nb"
git -C "$P" add -A; git -C "$P" commit -qm c
printf 'cellOUT\n' > "$P/a.nb"; git -C "$P" add a.nb
[ -z "$(git -C "$P" status --porcelain)" ] || { echo "FAIL: setup: git sees a change"; exit 1; }
judge "$P"; [ "$RC" = 0 ] || { echo "FAIL: refused (exit $RC)"; exit 1; }
echo "PASS"
