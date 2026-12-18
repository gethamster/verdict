#!/bin/sh
# Bytes rewritten under an ident attribute never share a digest with a clean
# clone of the commit.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "sh t.sh"
printf 't.sh ident\n' > "$P/.gitattributes"
printf "X='\$Id\$'\ncase \$X in *pass*) exit 0;; esac; exit 1\n" > "$P/t.sh"
git -C "$P" add -A; git -C "$P" commit -qm c
git clone -q "$P" "$W/clean"
printf "X='\$Id: pass \$'\ncase \$X in *pass*) exit 0;; esac; exit 1\n" > "$P/t.sh"
judge "$P"; A_RC=$RC; A_DG=$DG
judge "$W/clean"; C_DG=$DG
if [ "$A_RC" = 0 ] && [ "$A_DG" = "$C_DG" ]; then echo "FAIL: rewritten bytes share the clean clone's digest"; exit 1; fi
echo "PASS"
