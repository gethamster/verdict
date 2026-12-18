#!/bin/sh
# With fail-fast on, a check that could not run still stops the run as it
# does today: exit 3, an error naming the check, nothing recorded (show finds
# no verdict, and the store holds no attempt, evidence, verdict or check
# run), and the other checks killed with their process groups. That holds
# even when a check has already failed: one behind an optional obligation,
# which does not stop the run, fails 0.2 s in every time.
#  1. Default number of jobs: a check exits 127 after 0.6 s, beside a check
#     whose background subshell would write a marker after 20 s and a
#     mandatory check that would fail after 1.5 s. Exit 3, not a
#     reject, and the marker never appears.
#  2. --jobs 1, in the order: the optional failure, the check that exits 127,
#     then a check that writes a marker when it starts. Exit 3, and the
#     marker never appears.
#  3. A timeout is a could-not-run too: a check with timeout_secs = 1 that
#     would sleep 30 s, beside a mandatory check that would fail after 2.5 s.
#     Exit 3, with an error naming the check and saying it timed out.
# The contracts of 1 and 3 say `parallel = true`, so their checks run at
# once; could not run (127) on a machine whose default is below 2 checks at
# once.
# Fail-fast is turned on with OSS_VERDICT_FAIL_FAST=1 (switch.sh pins that it
# works), so that this script also runs, and passes, on a CLI without it.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
together 2
P1="$W/p1"; mkdir -p "$P1"
contract "$P1" p 'parallel = true' <<EOF
[[check]]
id = "sleeper"
run = "( sleep 20; touch $W/marker-1 ) & wait"

[[check]]
id = "opt-fails"
run = "sleep 0.2; exit 1"

[[check]]
id = "broken"
run = "sleep 0.6; exit 127"

[[check]]
id = "late-fail"
run = "sleep 1.5; exit 1"

[[obligation]]
id = "sleeper"
claim = "sleeper passes"
falsifier = "it fails"
check = "sleeper"

[[obligation]]
id = "opt-fails"
claim = "opt-fails passes"
falsifier = "it fails"
check = "opt-fails"
mandatory = false

[[obligation]]
id = "broken"
claim = "broken passes"
falsifier = "it fails"
check = "broken"

[[obligation]]
id = "late-fail"
claim = "late-fail passes"
falsifier = "it fails"
check = "late-fail"
EOF
commit "$P1"
P2="$W/p2"; mkdir -p "$P2"
contract "$P2" <<EOF
[[check]]
id = "opt-fails"
run = "exit 1"

[[check]]
id = "broken"
run = "exit 127"

[[check]]
id = "starts-last"
run = "touch $W/marker-2; sleep 1"

[[obligation]]
id = "opt-fails"
claim = "opt-fails passes"
falsifier = "it fails"
check = "opt-fails"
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
id = "opt-fails"
run = "sleep 0.2; exit 1"

[[check]]
id = "hang"
run = "sleep 30"
timeout_secs = 1

[[check]]
id = "late-fail"
run = "sleep 2.5; exit 1"

[[obligation]]
id = "opt-fails"
claim = "opt-fails passes"
falsifier = "it fails"
check = "opt-fails"
mandatory = false

[[obligation]]
id = "hang"
claim = "hang passes"
falsifier = "it fails"
check = "hang"

[[obligation]]
id = "late-fail"
claim = "late-fail passes"
falsifier = "it fails"
check = "late-fail"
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
cli run-1 --lock env OSS_VERDICT_FAIL_FAST=1 "$OV" run --store "sqlite://$W/s1.db" -q "$P1"
stops 1 "fail-fast, default jobs" broken
cli run-2 env OSS_VERDICT_FAIL_FAST=1 "$OV" run --jobs 1 --store "sqlite://$W/s2.db" -q "$P2"
stops 2 "fail-fast, --jobs 1" broken
cli run-3 --lock env OSS_VERDICT_FAIL_FAST=1 "$OV" run --store "sqlite://$W/s3.db" -q "$P3"
stops 3 "fail-fast, a timeout" hang
grep -qiE 'timed? ?out' "$W/run-3.err" || fail "fail-fast, a timeout: the error does not say the check timed out"
# The first marker would land 20 s after its check started, which was before
# its run ended.
sleep 21
[ ! -e "$W/marker-1" ] || fail "fail-fast, default jobs: the sleeping check ran to its end (its marker appeared)"
[ ! -e "$W/marker-2" ] || fail "fail-fast, --jobs 1: a check after the one that could not run started"
finish
