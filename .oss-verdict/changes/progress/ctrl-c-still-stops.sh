#!/bin/sh
# Ctrl-C still stops every running check as before, with progress shown (no
# -q), and progress does not keep the run alive. Adapted from the fail-fast
# contract's ctrl-c-still-stops.sh, with fail-fast off. Three checks each run
# a heartbeat loop, one of them in a background subshell; the contract says
# `parallel = true`, so all three run at once, and none fails. Once they beat, SIGINT goes to the
# oss-verdict process alone, as Ctrl-C in a terminal would reach it (the
# checks have sessions of their own). Every heartbeat stays still from 2 s
# after SIGINT on, the run exits 3, and nothing is recorded: show finds no verdict, and the store holds
# no attempt, evidence, verdict or check run. No stderr line gives a check a
# result, `pass(ed)` or `fail(ed)` nearest to its id (see `claims` in
# common.sh), since none ended. Each loop ends by itself after 60 s, so a run
# that fails this leaves nothing beating for long. See interrupt.py.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
WANT_EXIT=3
P="$W/p"; B="$W/beats"; mkdir -p "$P" "$B"
contract "$P" p 'parallel = true' <<EOF
[[check]]
id = "beat-a"
run = "i=0; while [ \$i -lt 300 ]; do echo >> $B/beat-a; sleep 0.2; i=\$((i + 1)); done"
timeout_secs = 120

[[check]]
id = "beat-b"
run = "i=0; while [ \$i -lt 300 ]; do echo >> $B/beat-b; sleep 0.2; i=\$((i + 1)); done"
timeout_secs = 120

[[check]]
id = "beat-c"
run = "( i=0; while [ \$i -lt 300 ]; do echo >> $B/beat-c; sleep 0.2; i=\$((i + 1)); done ) & wait"
timeout_secs = 120

[[obligation]]
id = "beat-a"
claim = "beat-a passes"
falsifier = "it fails"
check = "beat-a"

[[obligation]]
id = "beat-b"
claim = "beat-b passes"
falsifier = "it fails"
check = "beat-b"

[[obligation]]
id = "beat-c"
claim = "beat-c passes"
falsifier = "it fails"
check = "beat-c"
EOF
commit "$P"
S="sqlite://$W/s.db"
cli freeze "$OV" freeze --store "$S" "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr freeze)"; exit 1; }
set +e
python3 -I "$LIB/run.py" --lock timing --limit 120 --out "$W/driver.out" --err "$W/driver.err" -- \
  python3 -I "$LIB/interrupt.py" "$W/run.out" "$W/run.err" "$B" -- \
  "$OV" run --store "$S" "$P"
DRC=$?
set -e
[ "$DRC" = 0 ] || { echo "FAIL: setup: the interrupt driver failed (exit $DRC): $(head -c 600 "$W/driver.err" | tr '\n' ' ')"; exit 1; }
beating=$(sed -n 's/^beating //p' "$W/driver.out")
ended=$(sed -n 's/^exit //p' "$W/driver.out")
stopped=$(sed -n 's/^stopped //p' "$W/driver.out")
echo "checks beating when SIGINT was sent: $beating of 3"
echo "after SIGINT: exit $ended s; heartbeats stopped by 2 s: $stopped"
echo "stderr: $(cerr run)"
[ "${beating:-0}" -ge 1 ] || fail "no check was beating when SIGINT was due"
set -- $ended
[ "$1" = "$WANT_EXIT" ] || fail "the run ended with exit $ended, want exit $WANT_EXIT"
case $stopped in
  yes*) ;;
  *) fail "heartbeats still grew 2 s after SIGINT: ${stopped#no }" ;;
esac
claims "$W/run.err" beat-a,beat-b,beat-c beat-a,beat-b,beat-c
cli show "$OV" show --store "$S" "$P"
[ "$RC" = 2 ] || fail "show after the interrupted run: exit $RC, want 2 (no verdict) $(cerr show)"
n=$(held "$W/s.db")
[ "$n" = 0 ] || fail "the store holds $n attempt, evidence or verdict rows, want none"
finish
