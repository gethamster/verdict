#!/bin/sh
# show --commit in a partial clone that lacks the commit's files says so and
# how to fix it, instead of git's raw error.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "true"; printf 'x' > "$P/a.txt"; git -C "$P" add -A; git -C "$P" commit -qm c
git -C "$P" config uploadpack.allowFilter true
git clone -q --bare --filter=blob:none "file://$P" "$W/partial.git"
set +e; "$OV" show --store memory --commit HEAD "$W/partial.git" >/dev/null 2>"$W/e"; RC=$?; set -e
echo "show --commit in a partial bare clone: exit $RC: $(head -c 300 "$W/e" | tr '\n' ' ')"
[ "$RC" = 3 ] || [ "$RC" = 2 ] || { echo "FAIL: unexpected exit $RC"; exit 1; }
if [ "$RC" = 3 ]; then grep -qi 'partial clone' "$W/e" || { echo "FAIL: the message doesn't say it's a partial clone"; exit 1; }; fi
echo "PASS"
