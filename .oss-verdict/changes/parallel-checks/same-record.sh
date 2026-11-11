#!/bin/sh
# Under a contract that says `parallel = true`, a default run and a --jobs 1
# run on the same files record the same thing: the same decision, obligation
# states and evidence, with the evidence in the contract's obligation order
# even though the first obligation's check finishes last. Compared on the
# in-toto statements the runs print, without ids, timestamps, durations and
# how many checks ran at once (compare-records.py). The mandatory
# obligations pass, so the verdict is an accept and stopping early on a
# reject never comes into it. Could not run (127) on a machine whose default
# is below 2 checks at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
together 2
P="$W/p"; mkdir -p "$P"
contract "$P" p 'parallel = true' <<'EOT'
[[check]]
id = "slow-pass"
run = "sleep 1.5; echo slow-ok"
expect = "slow-ok"

[[check]]
id = "fast-fail"
run = "exit 3"

[[check]]
id = "mid-pass"
run = "sleep 0.5"

[[check]]
id = "no-expect"
run = "echo nope"
expect = "wanted"

[[obligation]]
id = "o1-slow"
claim = "slow-pass passes"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "o2-fast-fail"
claim = "fast-fail passes"
falsifier = "it fails"
check = "fast-fail"
mandatory = false

[[obligation]]
id = "o3-mid"
claim = "mid-pass passes"
falsifier = "it fails"
check = "mid-pass"

[[obligation]]
id = "o4-slow-again"
claim = "slow-pass passes, seen by a second obligation"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "o5-no-expect"
claim = "no-expect prints what it should"
falsifier = "it does not"
check = "no-expect"
mandatory = false
EOT
commit "$P"
cli default "$OV" run --store memory --format in-toto -q "$P"
echo "default run: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "the default run: exit $RC, want 0 (accept) $(cerr default)"
cli jobs-1 "$OV" run --jobs 1 --store memory --format in-toto -q "$P"
echo "--jobs 1 run: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "the --jobs 1 run: exit $RC, want 0 (accept) $(cerr jobs-1)"
python3 -I "$HERE/compare-records.py" "$W/default.out" "$W/jobs-1.out" || FAILED=1
finish
