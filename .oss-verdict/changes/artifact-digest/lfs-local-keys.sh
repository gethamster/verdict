#!/bin/sh
# An LFS repository is accepted with the settings git-lfs and users write
# into its own config (access, locksverify, url, fetchexclude).
. "$(dirname "$0")/setup.sh"
command -v git-lfs >/dev/null || { echo "could not run: git-lfs is not installed"; exit 127; }
git lfs install --skip-repo >/dev/null 2>&1
P="$W/p"; mkproj "$P" "true"
printf '*.bin filter=lfs diff=lfs merge=lfs -text\n' > "$P/.gitattributes"; printf 'data' > "$P/a.bin"
git -C "$P" add -A; git -C "$P" commit -qm c
git -C "$P" config "lfs.https://example.com/org/repo.git/info/lfs.access" basic
git -C "$P" config "lfs.https://example.com/org/repo.git/info/lfs.locksverify" false
git -C "$P" config lfs.fetchexclude "nothing/*"
judge "$P"
[ "$RC" = 0 ] || { echo "FAIL: an ordinary LFS repository was not accepted (exit $RC)"; exit 1; }
echo "PASS"
