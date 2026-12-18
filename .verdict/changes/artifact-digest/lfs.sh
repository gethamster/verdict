#!/bin/sh
# The repository's own config never makes Git LFS run a program from the
# files: neither an lfs.extension nor a command appended to the stock filter.
. "$(dirname "$0")/setup.sh"
command -v git-lfs >/dev/null || { echo "could not run: git-lfs is not installed"; exit 127; }
for mode in extension multiline; do
  P="$W/$mode"; mkproj "$P" "true"
  mkdir -p "$P/tools"; printf '#!/bin/sh\ntouch %s/ran-%s-$(cat %s/phase)\ncat\n' "$W" "$mode" "$W" > "$P/tools/x"; chmod +x "$P/tools/x"
  printf '*.bin filter=lfs diff=lfs merge=lfs -text\n' > "$P/.gitattributes"; printf 'data' > "$P/a.bin"
  git -C "$P" config filter.lfs.process "git-lfs filter-process"
  git -C "$P" config filter.lfs.required true
  if [ $mode = extension ]; then
    git -C "$P" config filter.lfs.clean "git-lfs clean -- %f"
    git -C "$P" config lfs.extension.x.clean "$P/tools/x %f"; git -C "$P" config lfs.extension.x.smudge cat; git -C "$P" config lfs.extension.x.priority 0
  else
    git -C "$P" config filter.lfs.clean "git-lfs clean -- %f
$P/tools/x"
    git -C "$P" config --unset filter.lfs.process
  fi
  echo setup > "$W/phase"; git -C "$P" add -A; git -C "$P" commit -qm c; echo judge > "$W/phase"
  printf 'more' >> "$P/a.bin"
  judge "$P"
  if [ -e "$W/ran-$mode-judge" ]; then echo "FAIL ($mode): a program from the files ran during the digest"; exit 1; fi
done
echo "PASS"
