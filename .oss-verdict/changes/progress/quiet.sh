#!/bin/sh
# -q shows none of it: no header, progress line, heartbeat or summary. A
# run with -q prints nothing at all on stderr when it accepts:
#  1. the contract of progress-lines.sh with --jobs 2 -q (changes, waiting,
#     and a summary that would mention CPUs);
#  2. a 35 s check with --jobs 1 -q --format in-toto, beside one that waits,
#     long enough for a heartbeat.
# Both scenario contracts say `parallel = true`, so --jobs decides how many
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
H="$W/h"; mkdir -p "$H"
{
  marked slow5 35
  marked after6 1
} | contract "$H" p 'parallel = true'
commit "$H"
cli changes "$OV" run --jobs 2 --store memory -q "$P"
echo "--jobs 2 -q: exit $RC in ${SECS}s; $(wc -c < "$W/changes.err" | tr -d ' ') bytes on stderr"
[ "$RC" = 0 ] || fail "--jobs 2 -q: exit $RC, want 0 (accept) $(cerr changes)"
[ ! -s "$W/changes.err" ] || fail "--jobs 2 -q: stderr is not empty: $(cerr changes)"
cli long "$OV" run --jobs 1 --format in-toto --store memory -q "$H"
echo "35 s check, --jobs 1 -q: exit $RC in ${SECS}s; $(wc -c < "$W/long.err" | tr -d ' ') bytes on stderr"
[ "$RC" = 0 ] || fail "35 s check -q: exit $RC, want 0 (accept) $(cerr long)"
[ ! -s "$W/long.err" ] || fail "35 s check -q: stderr is not empty: $(cerr long)"
finish
