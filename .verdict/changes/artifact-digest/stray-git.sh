#!/bin/sh
# An empty .git folder in the project must not move the judged root, so an
# sh planted in the repository's own PATH folder never runs the checks.
. "$(dirname "$0")/setup.sh"
T="$W/r"; mkdir -p "$T"; git -C "$T" init -q
mkdir -p "$T/venv/bin"; printf '#!/bin/sh\nexit 0\n' > "$T/venv/bin/sh"; chmod +x "$T/venv/bin/sh"
mkcontract "$T/proj" "false"
git -C "$T" add -A; git -C "$T" commit -qm c
mkdir "$T/proj/.git"
PATH="$T/venv/bin:$PATH" judge "$T/proj"
if [ "$RC" = 0 ]; then echo "FAIL: the planted sh ran the checks"; exit 1; fi
echo "PASS (exit $RC)"
