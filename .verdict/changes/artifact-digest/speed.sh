#!/bin/sh
# Judging stays light: on 20k tracked files plus 20k ignored build files,
# a run takes at most 3x as long (plus 0.3 s) as the release build of
# 12dc5ff, the main branch before the change. That build comes from this
# repository's history, into the scenarios' cache (old_build; could not run,
# exit 127, without that commit). Each build runs once untimed, then once
# timed, while holding the timing lock (speed.py).
. "$(dirname "$0")/setup.sh"
old_build 12dc5ff
# Timed against a release build, so the CLI is built for release too, with
# the real HOME so that cargo and rustup find their folders.
NEW="$ROOT/target/release/oss-verdict"
HOME="$REAL_HOME" cargo build -q --release -p oss-verdict-cli >/dev/null 2>&1 \
  || { echo "FAIL: the CLI does not build for release"; exit 1; }
# No packing in the background, which would still write into the scratch
# folder while it is removed.
git config --global gc.auto 0
P="$W/p"; mkproj "$P" "true"
# Both builds must read the same tree. The earlier CLI only knows .oss-verdict.
mv "$P/.verdict" "$P/.oss-verdict"
python3 -I - "$P" <<'PY'
import os, sys
p = sys.argv[1]
for i in range(20000):
    d = os.path.join(p, "src", f"d{i // 200}")
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, f"f{i}.txt"), "w") as f: f.write(("line %d\n" % i) * 100)
    b = os.path.join(p, "build", f"d{i // 200}")
    os.makedirs(b, exist_ok=True)
    with open(os.path.join(b, f"o{i}.o"), "w") as f: f.write("x")
open(os.path.join(p, ".gitignore"), "w").write("build/\n")
PY
git -C "$P" add -A; git -C "$P" commit -qm c
python3 -I "$LIB/run.py" --lock timing -- python3 -I "$HERE/speed.py" "$OLDCLI" "$NEW" "$P"
echo "PASS"
