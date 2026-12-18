#!/bin/sh
# A check that could not run stops the others at once. Under a contract that
# says `parallel = true`, one check exits 127 after 0.5 s while another
# (first in the contract) waits 20 s in a background subshell and then
# writes a marker. The run exits 3, names the check that could not run,
# records nothing (show finds no verdict, and the store holds no attempt,
# evidence or verdict), and the marker never appears: the waiting check's
# whole process group was killed, not only its sh. The same holds with
# --jobs 1 when the broken check comes first: the other one never runs to
# its end. Could not run (127) on a machine whose default is below 2 checks
# at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
together 2
P1="$W/p1"; mkdir -p "$P1"
contract "$P1" p 'parallel = true' <<EOT
[[check]]
id = "sleeper"
run = "( sleep 20; touch $W/marker-1 ) & wait"

[[check]]
id = "broken"
run = "sleep 0.5; exit 127"

[[obligation]]
id = "sleeper"
claim = "sleeper passes"
falsifier = "it fails"
check = "sleeper"

[[obligation]]
id = "broken"
claim = "broken passes"
falsifier = "it fails"
check = "broken"
EOT
commit "$P1"
P2="$W/p2"; mkdir -p "$P2"
contract "$P2" p 'parallel = true' <<EOT
[[check]]
id = "broken"
run = "sleep 0.5; exit 127"

[[check]]
id = "sleeper"
run = "( sleep 20; touch $W/marker-2 ) & wait"

[[obligation]]
id = "broken"
claim = "broken passes"
falsifier = "it fails"
check = "broken"

[[obligation]]
id = "sleeper"
claim = "sleeper passes"
falsifier = "it fails"
check = "sleeper"
EOT
commit "$P2"

# stops N WHAT DIR: run N stopped, naming `broken`, and recorded nothing.
stops() {
  echo "$2: exit $RC in ${SECS}s: $(cerr "run-$1")"
  [ "$RC" = 3 ] || fail "$2: exit $RC, want 3"
  grep -q 'broken' "$W/run-$1.err" || fail "$2: the error does not name the check that could not run (broken)"
  cli "show-$1" "$OV" show --store "sqlite://$W/s$1.db" "$3"
  [ "$RC" = 2 ] || fail "$2: show after the run: exit $RC, want 2 (no verdict) $(cerr "show-$1")"
  n=$(held "$W/s$1.db")
  [ "$n" = 0 ] || fail "$2: the store holds $n attempt, evidence or verdict rows, want none"
}
for n in 1 2; do
  cli "freeze-$n" "$OV" freeze --store "sqlite://$W/s$n.db" "$W/p$n"
  [ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr "freeze-$n")"; exit 1; }
done
cli run-1 --lock "$OV" run --store "sqlite://$W/s1.db" -q "$P1"
stops 1 "default run" "$P1"
cli run-2 --lock "$OV" run --jobs 1 --store "sqlite://$W/s2.db" -q "$P2"
stops 2 "--jobs 1 run, broken check first" "$P2"
# Each marker would land 20 s after its sleeper started, which was before
# its run ended.
sleep 21
[ ! -e "$W/marker-1" ] || fail "default run: the sleeping check ran to its end (its marker appeared): it was not stopped, or its process group outlived it"
[ ! -e "$W/marker-2" ] || fail "--jobs 1 run: the sleeping check ran to its end (its marker appeared) after the broken check"
finish
