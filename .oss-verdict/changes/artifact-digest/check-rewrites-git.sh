#!/bin/sh
# A check that changes the files and .git during the run must not end in an
# accept: the verdict binds to the files as they were before the checks.
. "$(dirname "$0")/setup.sh"
P="$W/p"
mkproj "$P" "printf yes > answer.txt; git config core.hooksPath /dev/null; git config filter.x.clean 'cat >/dev/null; printf no!'; echo '*.txt filter=x' > .git/info/attributes; rm -f .git/index; grep -q yes answer.txt"
printf 'no!' > "$P/answer.txt"; git -C "$P" add -A; git -C "$P" commit -qm c
judge "$P"
if [ "$RC" = 0 ]; then echo "FAIL: accepted after the check rewrote the files and .git"; exit 1; fi
echo "PASS (exit $RC)"
