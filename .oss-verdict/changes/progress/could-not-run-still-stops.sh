#!/bin/sh
# A check that could not run still stops the run as before, with progress
# shown (no -q): exit 3, an error naming the check, nothing recorded (show
# finds no verdict, and the store holds no attempt, evidence, verdict or
# check run), and the other checks killed with their process groups. And no
# stderr line gives a result, `pass(ed)` or `fail(ed)` nearest to its id
# (see `claims` in common.sh), to a check that could not run, was killed or
# never started; opt-bad, which did fail, may have one. Adapted from the
# fail-fast contract's could-not-run-still-stops.sh:
#  1. `parallel = true`, default jobs, fail-fast off: broken exits 127 after
#     0.6 s, beside sleeper, whose background subshell would write a marker
#     after 20 s, late-bad, which would fail after 1.5 s, and opt-bad, which
#     fails after 0.2 s behind an optional obligation. Exit 3, and the
#     marker never appears.
#  2. --jobs 1: opt-bad fails, broken exits 127, and starts-last would write
#     a marker as it starts. Exit 3, and the marker never appears.
#  3. A timeout, with `parallel = true` and $OSS_VERDICT_FAIL_FAST=1: hang
#     has timeout_secs = 1 and would sleep 30 s, beside late-bad (fails
#     after 2.5 s) and opt-bad. Exit 3, with an error naming hang and saying
#     it timed out.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
P1="$W/p1"; mkdir -p "$P1"
contract "$P1" p 'parallel = true' <<EOF
[[check]]
id = "sleeper"
run = "( sleep 20; touch $W/marker-1 ) & wait"

[[check]]
id = "opt-bad"
run = "sleep 0.2; exit 1"

[[check]]
id = "broken"
run = "sleep 0.6; exit 127"

[[check]]
id = "late-bad"
run = "sleep 1.5; exit 1"

[[obligation]]
id = "sleeper"
claim = "sleeper passes"
falsifier = "it fails"
check = "sleeper"

[[obligation]]
id = "opt-bad"
claim = "opt-bad passes"
falsifier = "it fails"
check = "opt-bad"
mandatory = false

[[obligation]]
id = "broken"
claim = "broken passes"
falsifier = "it fails"
check = "broken"

[[obligation]]
id = "late-bad"
claim = "late-bad passes"
falsifier = "it fails"
check = "late-bad"
EOF
commit "$P1"
P2="$W/p2"; mkdir -p "$P2"
contract "$P2" <<EOF
[[check]]
id = "opt-bad"
run = "exit 1"

[[check]]
id = "broken"
run = "exit 127"

[[check]]
id = "starts-last"
run = "touch $W/marker-2; sleep 1"

[[obligation]]
id = "opt-bad"
claim = "opt-bad passes"
falsifier = "it fails"
check = "opt-bad"
mandatory = false

[[obligation]]
id = "broken"
claim = "broken passes"
falsifier = "it fails"
check = "broken"

[[obligation]]
id = "starts-last"
claim = "starts-last passes"
falsifier = "it fails"
check = "starts-last"
EOF
commit "$P2"
P3="$W/p3"; mkdir -p "$P3"
contract "$P3" p 'parallel = true' <<'EOF'
[[check]]
id = "opt-bad"
run = "sleep 0.2; exit 1"

[[check]]
id = "hang"
run = "sleep 30"
timeout_secs = 1

[[check]]
id = "late-bad"
run = "sleep 2.5; exit 1"

[[obligation]]
id = "opt-bad"
claim = "opt-bad passes"
falsifier = "it fails"
check = "opt-bad"
mandatory = false

[[obligation]]
id = "hang"
claim = "hang passes"
falsifier = "it fails"
check = "hang"

[[obligation]]
id = "late-bad"
claim = "late-bad passes"
falsifier = "it fails"
check = "late-bad"
EOF
commit "$P3"

# stops N WHAT CHECK: run N exited 3 naming CHECK, and recorded nothing.
stops() {
  echo "$2: exit $RC in ${SECS}s: $(cerr "run-$1")"
  [ "$RC" = 3 ] || fail "$2: exit $RC, want 3"
  grep -q -- "$3" "$W/run-$1.err" || fail "$2: the error does not name the check that could not run ($3)"
  cli "show-$1" "$OV" show --store "sqlite://$W/s$1.db" "$W/p$1"
  [ "$RC" = 2 ] || fail "$2: show after the run: exit $RC, want 2 (no verdict) $(cerr "show-$1")"
  m=$(held "$W/s$1.db")
  [ "$m" = 0 ] || fail "$2: the store holds $m attempt, evidence or verdict rows, want none"
}
for n in 1 2 3; do
  cli "freeze-$n" "$OV" freeze --store "sqlite://$W/s$n.db" "$W/p$n"
  [ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr "freeze-$n")"; exit 1; }
done
cli run-1 --lock "$OV" run --store "sqlite://$W/s1.db" "$P1"
stops 1 "default jobs" broken
claims "$W/run-1.err" sleeper,broken,late-bad sleeper,opt-bad,broken,late-bad
cli run-2 "$OV" run --jobs 1 --store "sqlite://$W/s2.db" "$P2"
stops 2 "--jobs 1" broken
claims "$W/run-2.err" broken,starts-last opt-bad,broken,starts-last
cli run-3 --lock env OSS_VERDICT_FAIL_FAST=1 "$OV" run --store "sqlite://$W/s3.db" "$P3"
stops 3 "a timeout, fail-fast on" hang
grep -qiE 'timed? ?out' "$W/run-3.err" || fail "a timeout: the error does not say the check timed out"
claims "$W/run-3.err" hang,late-bad opt-bad,hang,late-bad
# The first marker would land 20 s after its check started, which was before
# its run ended.
sleep 21
[ ! -e "$W/marker-1" ] || fail "default jobs: the sleeping check ran to its end (its marker appeared)"
[ ! -e "$W/marker-2" ] || fail "--jobs 1: a check after the one that could not run started"
finish
