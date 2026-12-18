#!/bin/sh
# A check that turns a judged file or link into a folder, or fills a recorded
# empty folder, stops the run: the verdict never names bytes the later checks
# didn't see.
. "$(dirname "$0")/setup.sh"
j() { set +e; "$OV" run --store memory -q "$1" >/dev/null 2>&1; RC=$?; set -e; echo "$2: exit $RC"; [ "$RC" = 3 ] || { echo "FAIL: $2 was not stopped"; exit 1; }; }
P="$W/p1"; mkproj "$P" "rm bad.py && mkdir bad.py"; echo bad > "$P/bad.py"; git -C "$P" add -A; git -C "$P" commit -qm c; j "$P" "file to empty folder"
P="$W/p2"; mkproj "$P" "rm bad.py && mkdir bad.py && touch bad.py/x.log"; echo '*.log' > "$P/.gitignore"; echo bad > "$P/bad.py"; git -C "$P" add -A; git -C "$P" commit -qm c; j "$P" "file to folder of ignored files"
P="$W/p3"; mkproj "$P" "rm l && mkdir l"; mkdir "$P/t"; echo x > "$P/t/x"; ln -s t "$P/l"; git -C "$P" add -A; git -C "$P" commit -qm c; j "$P" "link to folder"
P="$W/p4"; mkproj "$P" "touch e/x.log"; echo '*.log' > "$P/.gitignore"; git -C "$P" add -A; git -C "$P" commit -qm c; mkdir "$P/e"; j "$P" "empty folder filled"
echo "PASS"
