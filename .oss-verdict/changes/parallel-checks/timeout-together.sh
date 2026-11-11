#!/bin/sh
# Timeouts still apply when checks run together. Under a contract that says
# `parallel = true`, a check with timeout_secs = 2 that would sleep 30 s,
# while a background loop it started beats into a file, runs beside a check
# that passes at once. The run exits 3, naming the check and saying it timed
# out, and the loop stops with it.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/p"; mkdir -p "$P"
contract "$P" p 'parallel = true' <<EOT
[[check]]
id = "hang"
run = "( while :; do echo beat >> $W/beat; sleep 0.2; done ) & sleep 30"
timeout_secs = 2

[[check]]
id = "quick"
run = "true"

[[obligation]]
id = "hang"
claim = "hang passes"
falsifier = "it fails"
check = "hang"

[[obligation]]
id = "quick"
claim = "quick passes"
falsifier = "it fails"
check = "quick"
EOT
commit "$P"
cli run --lock "$OV" run --store memory -q "$P"
echo "run: exit $RC in ${SECS}s: $(cerr run)"
[ "$RC" = 3 ] || fail "exit $RC, want 3"
grep -q 'hang' "$W/run.err" || fail "the error does not name the check that timed out (hang)"
grep -qiE 'timed? ?out' "$W/run.err" || fail "the error does not say the check timed out"
size() { wc -c < "$W/beat" 2>/dev/null | tr -d ' ' || echo 0; }
sleep 0.5
before=$(size)
sleep 1
after=$(size)
[ "${before:-0}" -gt 0 ] || fail "the check's background loop never ran"
[ "$before" = "$after" ] || fail "the timed-out check's background loop kept running after the run ($before then $after bytes)"
finish
