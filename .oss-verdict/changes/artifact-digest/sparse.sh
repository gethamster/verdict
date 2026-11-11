#!/bin/sh
# A sparse checkout must not hide a changed tracked file from the digest.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "sh lib/test.sh"
mkdir -p "$P/lib"; printf 'exit 1\n' > "$P/lib/test.sh"; git -C "$P" add -A; git -C "$P" commit -qm c
printf 'exit 0\n' > "$P/lib/test.sh"
git -C "$P" config core.sparseCheckout true; printf '/.oss-verdict/\n' > "$P/.git/info/sparse-checkout"
judge "$P"; A_RC=$RC; A_DG=$DG
git clone -q "$P" "$W/clean"; judge "$W/clean"; C_DG=$DG
if [ "$A_RC" = 0 ] && [ "$A_DG" = "$C_DG" ]; then echo "FAIL: accepted a failing tree"; exit 1; fi
echo "PASS"
