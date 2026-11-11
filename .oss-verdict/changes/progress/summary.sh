#!/bin/sh
# A summary line when the checks end. Without -q, after the last check's end
# line `oss-verdict run` prints a line on stderr giving the run's wall time
# and the total time checks spent waiting for a free slot. When that waiting
# time is above zero, the line says that more CPUs would run more checks at
# once; when nothing waited, nothing after the checks end mentions CPUs.
# Read as progress.py says (--summary): the line has a word starting with
# "wait", a duration that is the elapsed time, and another that is the
# waiting total; the hint is read as the line mentioning "CPU". What the
# hint says beyond that is for review.
# The contract of progress-lines.sh (alpha1 2 s, bravo2 9 s and failing
# behind an optional obligation, charlie3 2 s, delta4 2 s):
#  1. --jobs 2: charlie3 waits 2 s and delta4 4 s, 6 s in all, in a run of
#     about 9 s. The summary gives both and mentions CPUs.
#  2. --jobs 4: all four start at once and nothing waits. The summary gives
#     the wall time and a waiting time of 0, and nothing after the checks end
#     mentions CPUs.
# The scenario contract says `parallel = true`, so --jobs decides how many
# checks run at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
P="$W/p"; mkdir -p "$P"
{
  marked alpha1 2
  marked bravo2 9 1 false
  marked charlie3 2
  marked delta4 2
} | contract "$P" p 'parallel = true'
commit "$P"
SPEC=alpha1=pass:2,bravo2=fail:9,charlie3=pass:2,delta4=pass:2
timed waited "$OV" run --jobs 2 --store memory "$P"
echo "--jobs 2: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "--jobs 2: exit $RC, want 0 (accept) $(cerr waited)"
progress waited --checks "$SPEC" --summary
timed no-wait "$OV" run --jobs 4 --store memory "$P"
echo "--jobs 4: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "--jobs 4: exit $RC, want 0 (accept) $(cerr no-wait)"
progress no-wait --checks "$SPEC" --summary
finish
