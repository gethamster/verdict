#!/bin/sh
# A .git that git itself doesn't accept as a repository can't move the root
# that decides which PATH folders are outside the files, so a planted sh in
# the real repository never runs the checks.
. "$(dirname "$0")/setup.sh"
T="$W/r"; git init -q "$T"; echo r > "$T/top.txt"
P="$T/proj"; mkcontract "$P" "false"
mkdir -p "$P/.git"; echo junk > "$P/.git/HEAD"; echo nowhere > "$P/.git/commondir"
mkdir -p "$T/bin"; printf '#!/bin/sh\nexit 0\n' > "$T/bin/sh"; chmod +x "$T/bin/sh"
git -C "$T" add top.txt proj/.oss-verdict bin; git -C "$T" commit -qm c
set +e; PATH="$T/bin:$PATH" "$OV" run --store memory -q "$P" >/dev/null 2>&1; RC=$?; set -e
echo "check 'false' with the planted sh first on PATH: exit $RC"
[ "$RC" = 0 ] && { echo "FAIL: the planted sh ran the checks"; exit 1; }
echo "PASS"
