#!/bin/sh
# Faster on a big repository. A committed project of 30,000 files of 8 KiB
# (240 MiB) in folders of 100, whose one check is `true`. The CLI is its
# release build, and "main" is the release build of b9f2d9c, the commit
# before the CLI kept anything between runs, built from this repository's
# history into the scenarios' cache (old_build; could not run, exit 127,
# without that commit). Wall times, each the median of 5, taken alternately
# with main's while holding the timing lock, after one untimed run of each:
#  - show (no verdict, exit 2), judged CLI after a run left what it keeps,
#    over main's show: at most 0.5;
#  - show --no-cache over main's show: at most 1.25 (main against itself measured 0.88);
#  - run -q --store memory --no-cache (a fresh run each time) over main's
#    run -q --store memory: at most 0.8;
#  - run -q --store memory (the judged CLI's second and later runs, which may
#    use what earlier ones kept) over main's run: at most 0.5.
# Every run accepts and every show exits 2.
. "$(dirname "$0")/../../lib/lib.sh"
old_build b9f2d9c
REF=$OLDCLI
# Timed against a release build, so the CLI is built for release too, with
# the real HOME so that cargo and rustup find their folders.
OVR="$ROOT/target/release/oss-verdict"
HOME="$REAL_HOME" cargo build -q --release -p oss-verdict-cli >/dev/null 2>&1 \
  || { echo "FAIL: the CLI does not build for release"; exit 1; }
P="$W/p"
mkdir -p "$P"
python3 -I "$HERE/gen.py" "$P" 30000 8192
simple "$P"
# Both builds must read the same tree. The earlier CLI only knows .oss-verdict.
mv "$P/.verdict" "$P/.oss-verdict"
commit "$P"
mkdir -p "$W/refhome"
HOME="$W/refhome" "$REF" freeze --store "sqlite://$W/m.db" "$P" >/dev/null 2>&1
"$OVR" freeze --store "sqlite://$W/s.db" "$P" >/dev/null 2>&1
# The timing lock is held for the whole measurement (run.py).
python3 -I "$LIB/run.py" --lock timing -- python3 -I "$HERE/timeit.py" "$REF" "$OVR" "$P" "$W" || FAILED=1
finish
