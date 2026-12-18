#!/bin/sh
# Check output can be attributed. Under a contract that says `parallel =
# true`, without -q, in a default run and with --jobs 1, every line a check
# prints, on its stdout or stderr, is shown on the run's stderr in full, on
# a line of its own tagged with the check's id, even while another check
# prints at the same time and lines arrive in pieces. A check's lines from
# one stream keep their order, and a last line without a newline is shown
# too. The tag's format is free. With -q no check output is shown. The
# checks' `expect` still matches the untagged output. See talk.sh and
# attribution.py.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/p"; mkdir -p "$P"
contract "$P" p 'parallel = true' <<EOT
[[check]]
id = "alpha"
run = "$HERE/talk.sh AAA BBB $W/barrier"
expect = "AAA-done"

[[check]]
id = "bravo"
run = "$HERE/talk.sh BBB AAA $W/barrier"
expect = "BBB-done"

[[obligation]]
id = "alpha"
claim = "alpha passes"
falsifier = "it fails"
check = "alpha"

[[obligation]]
id = "bravo"
claim = "bravo passes"
falsifier = "it fails"
check = "bravo"
EOT
commit "$P"
mkdir "$W/meet-shown" "$W/meet-one" "$W/meet-quiet"
printf '%s\n' "$W/meet-shown" > "$W/barrier"
cli shown "$OV" run --store memory "$P"
echo "run without -q: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "run without -q: exit $RC, want 0 (accept) $(cerr shown)"
python3 -I "$HERE/attribution.py" "$W/shown.err" "$W/shown.out" || FAILED=1
# One at a time, the lines are tagged too (each check waits 3 s for the
# other, which never comes).
printf '%s\n' "$W/meet-one" > "$W/barrier"
cli one "$OV" run --jobs 1 --store memory "$P"
echo "run with --jobs 1, without -q: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "run with --jobs 1 without -q: exit $RC, want 0 (accept) $(cerr one)"
python3 -I "$HERE/attribution.py" "$W/one.err" "$W/one.out" || FAILED=1
printf '%s\n' "$W/meet-quiet" > "$W/barrier"
cli quiet "$OV" run --store memory -q "$P"
echo "run with -q: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "run with -q: exit $RC, want 0 (accept) $(cerr quiet)"
if grep -qE 'AAA-|BBB-' "$W/quiet.err" "$W/quiet.out"; then fail "-q still shows check output"; fi
finish
