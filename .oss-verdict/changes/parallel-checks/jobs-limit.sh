#!/bin/sh
# Under a contract that says `parallel = true`, --jobs N, else
# $OSS_VERDICT_JOBS, runs at most N checks at once: with 1, never two at the
# same time. The flag wins over the variable. Four checks of 1 s each log
# when they start and end to a file outside the judged files; the log shows
# how many ran at once. Control: with neither set, they overlap. Could not
# run (127) on a machine whose default is below 2 checks at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
together 2
P="$W/p"
L="$W/stamps"
{ for c in a b c d; do check "$c" "$(stamped "$c" 1 "$L")"; done; } | contract "$P" p 'parallel = true'
commit "$P"

# at NAME CMD...: run CMD with the checks logging to $L, which then moves to
# $W/NAME.stamps. Sets RC and MAX.
at() {
  aname=$1; shift
  cli "$aname" --lock "$@"
  MAX=$(peak "$L")
  mv "$L" "$W/$aname.stamps" 2>/dev/null || true
  echo "$aname: exit $RC in ${SECS}s; most at once: $MAX"
  [ "$RC" = 0 ] || fail "$aname: exit $RC, want 0 (accept) $(cerr "$aname")"
}
# most N WHAT: after an accepted run, MAX is exactly N.
most() { [ "$RC" != 0 ] || [ "$MAX" = "$1" ] || fail "$2: most checks at once was $MAX, want $1"; }

at default "$OV" run --store memory -q "$P"
case $RC.$MAX in
  0.[2-9] | [!0]*) ;;
  *) fail "with neither --jobs nor OSS_VERDICT_JOBS the checks did not overlap ($MAX)" ;;
esac
at jobs-1 "$OV" run --jobs 1 --store memory -q "$P"
most 1 "--jobs 1"
at env-1 env OSS_VERDICT_JOBS=1 "$OV" run --store memory -q "$P"
most 1 "OSS_VERDICT_JOBS=1"
at jobs-2 "$OV" run --jobs 2 --store memory -q "$P"
most 2 "--jobs 2"
at flag-wins env OSS_VERDICT_JOBS=4 "$OV" run --jobs 1 --store memory -q "$P"
most 1 "OSS_VERDICT_JOBS=4 with --jobs 1"
finish
