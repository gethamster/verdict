#!/bin/sh
# A heartbeat at least every 30 s while nothing changes. Pinned on a real
# 35 s check, with no test-only setting: with --jobs 1, slow5 sleeps 35 s
# while after6 waits, then after6 takes 1 s. While slow5 runs (from 1 s
# after it starts to 0.5 s before it ends), at least one progress line comes
# that names slow5 with the elapsed time and 1 waiting, as every progress
# line must (progress.py --heartbeat), and from slow5's start to its end no
# more than 31 s pass without a progress line (30 s, plus 1 s for a loaded
# machine).
# The scenario contract says `parallel = true`, so --jobs decides how many
# checks run at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
P="$W/p"; mkdir -p "$P"
{
  marked slow5 35
  marked after6 1
} | contract "$P" p 'parallel = true'
commit "$P"
timed run "$OV" run --jobs 1 --store memory "$P"
echo "run: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "exit $RC, want 0 (accept) $(cerr run)"
progress run --checks slow5=pass:35,after6=pass:1 --heartbeat slow5:1
finish
