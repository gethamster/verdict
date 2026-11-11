#!/bin/sh
# It works the same with --jobs 1, the realistic 1-vCPU case, where waiting
# time adds up across the queue. Three checks one at a time: one1 passes
# after 4 s, two2 after 2 s, and three3 fails after 2 s behind an optional
# obligation (the run accepts). Every start and end has its progress line,
# with 2, then 1, then 0 waiting (progress.py --events); and the summary
# gives a wall time of about 8 s and a waiting total of about 10 s (two2
# waited 4 s and three3 6 s), and mentions CPUs (--summary).
# The scenario contract says `parallel = true`, so --jobs decides how many
# checks run at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
P="$W/p"; mkdir -p "$P"
{
  marked one1 4
  marked two2 2
  marked three3 2 1 false
} | contract "$P" p 'parallel = true'
commit "$P"
timed run "$OV" run --jobs 1 --store memory "$P"
echo "run: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "exit $RC, want 0 (accept) $(cerr run)"
progress run --checks one1=pass:4,two2=pass:2,three3=fail:2 --events --summary
finish
