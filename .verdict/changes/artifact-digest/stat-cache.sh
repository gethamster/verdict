#!/bin/sh
# Content, not git's cached view: a same-size edit with its time restored,
# under the repository's own stat settings, must not bind to the old bytes.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "grep -q yes answer.txt"
printf 'no!' > "$P/answer.txt"; touch -t 202001010000 "$P/answer.txt"; git -C "$P" add -A; git -C "$P" commit -qm c
touch -r "$P/answer.txt" "$W/stamp"
git -C "$P" config core.trustctime false; git -C "$P" config core.checkStat minimal
printf 'yes' > "$P/answer.txt"; touch -r "$W/stamp" "$P/answer.txt"
judge "$P"; A_RC=$RC; A_DG=$DG
git clone -q "$P" "$W/clean"; judge "$W/clean"; C_DG=$DG
if [ "$A_RC" = 0 ] && [ "$A_DG" = "$C_DG" ]; then echo "FAIL: accepted the edited bytes under the committed digest"; exit 1; fi
echo "PASS"
