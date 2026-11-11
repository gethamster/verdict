#!/bin/sh
# A progress line on every change. Without -q, `oss-verdict run` prints a
# line on stderr when a check starts, when it ends (with its result and its
# own duration), and when one starts after waiting. Each line gives the time
# since the run started, the ids of the checks running now, and how many are
# still waiting. Lines are read as progress.py says (--events); the wording
# is free.
# Four checks with --jobs 2, each touching a marker as it starts and ends:
# alpha1 passes after 2 s, bravo2 fails after 9 s (behind an optional
# obligation, so the run accepts), charlie3 and delta4 pass after 2 s. So
# alpha1 and bravo2 start at once with 2 waiting; charlie3 starts when
# alpha1 ends at 2 s (1 waiting), delta4 when charlie3 ends at 4 s (0
# waiting); delta4 ends at 6 s and bravo2 at 9 s. Changes are at least 2 s
# apart, so the slack progress.py allows around each one never covers the
# next.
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
timed run "$OV" run --jobs 2 --store memory "$P"
echo "run: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "exit $RC, want 0 (accept) $(cerr run)"
progress run --checks alpha1=pass:2,bravo2=fail:9,charlie3=pass:2,delta4=pass:2 --events
finish
