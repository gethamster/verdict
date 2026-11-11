#!/bin/sh
# How fail-fast is turned on and off. The flag is --fail-fast (on),
# --fail-fast=true (on) or --fail-fast=false (off), a value only ever after
# `=`, so `run --fail-fast DIR` judges DIR with it on; the variable
# $OSS_VERDICT_FAIL_FAST is 1 or true (on), 0 or false (off). The flag wins
# over the variable, and when the flag is given the variable is not read, as
# with --jobs and $OSS_VERDICT_JOBS. With neither, it is off
# (runs-everything-by-default.sh). Any other value of either, such as
# `maybe`, `2` or an empty variable, stops the run with exit 3, naming the
# flag or the variable, before any check runs.
#
# On or off is read off the verdict: a mandatory check fails after 0.3 s
# beside one that would pass after 2 s. On, the run rejects with the slow
# check's obligation unknown (no evidence) and a note that it stopped early;
# off, it rejects having weighed the slow check's pass, with no such note.
# The scenario's contract says `parallel = true`, so its checks run at
# once; could not run (127) on a machine whose default is below 2 checks
# at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
together 2
P="$W/p"; mkdir -p "$P"
contract "$P" p 'parallel = true' <<'EOF'
[[check]]
id = "slow-pass"
run = "sleep 2"

[[check]]
id = "fails-soon"
run = "sleep 0.3; exit 1"

[[obligation]]
id = "slow"
claim = "slow-pass passes"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "soon"
claim = "fails-soon passes"
falsifier = "it fails"
check = "fails-soon"
EOF
commit "$P"
R="$W/r"; mkdir -p "$R"
contract "$R" <<EOF
[[check]]
id = "marks"
run = "touch $W/refused-run-ran-a-check"

[[obligation]]
id = "marks"
claim = "marks passes"
falsifier = "it fails"
check = "marks"
EOF
commit "$R"

n=0
# judge WANT WHAT NAME: run NAME (on P) shows fail-fast was WANT (on or off).
judge() {
  echo "$2: exit $RC in ${SECS}s"
  if [ "$RC" != 1 ]; then
    fail "$2: exit $RC, want 1 (reject) $(cerr "$3")"
  elif [ "$1" = on ]; then
    verdict "$W/$3.out" --name "$2 (want on)" --decision reject --ob slow=unknown:0 \
      --ob soon=contradicted:1 --checks fails-soon --stopped slow-pass
  else
    verdict "$W/$3.out" --name "$2 (want off)" --decision reject --ob slow=supported:1 \
      --ob soon=contradicted:1 --checks fails-soon,slow-pass --no-stop
  fi
}
# mode WANT WHAT CMD...: run CMD (oss-verdict run behind env, given P's
# flags) on P and check that fail-fast was WANT.
mode() {
  want=$1; what=$2; shift 2
  n=$((n + 1))
  cli "m$n" "$@" --store memory --format in-toto -q "$P"
  judge "$want" "$what" "m$n"
}
# refused WHAT NAMED CMD...: CMD (behind env, given R's flags) exits 3, its
# error names NAMED, and no check ran.
refused() {
  what=$1; named=$2; shift 2
  n=$((n + 1))
  cli "r$n" "$@" --store memory -q "$R"
  echo "$what: exit $RC: $(cerr "r$n")"
  [ "$RC" = 3 ] || fail "$what: exit $RC, want 3 (refused)"
  grep -qF -- "$named" "$W/r$n.err" || fail "$what: the error does not name $named"
}

mode on "OSS_VERDICT_FAIL_FAST=1" env OSS_VERDICT_FAIL_FAST=1 "$OV" run
mode on "OSS_VERDICT_FAIL_FAST=true" env OSS_VERDICT_FAIL_FAST=true "$OV" run
mode off "OSS_VERDICT_FAIL_FAST=0" env OSS_VERDICT_FAIL_FAST=0 "$OV" run
mode off "OSS_VERDICT_FAIL_FAST=false" env OSS_VERDICT_FAIL_FAST=false "$OV" run
mode on "--fail-fast" "$OV" run --fail-fast
mode on "--fail-fast=true" "$OV" run --fail-fast=true
mode off "--fail-fast=false" "$OV" run --fail-fast=false
mode on "OSS_VERDICT_FAIL_FAST=0 with --fail-fast" env OSS_VERDICT_FAIL_FAST=0 "$OV" run --fail-fast
mode off "OSS_VERDICT_FAIL_FAST=1 with --fail-fast=false" env OSS_VERDICT_FAIL_FAST=1 "$OV" run --fail-fast=false
mode on "OSS_VERDICT_FAIL_FAST=maybe with --fail-fast" env OSS_VERDICT_FAIL_FAST=maybe "$OV" run --fail-fast
mode off "OSS_VERDICT_FAIL_FAST=maybe with --fail-fast=false" env OSS_VERDICT_FAIL_FAST=maybe "$OV" run --fail-fast=false
# A value is given only after `=`: the project directory right after a bare
# --fail-fast is the directory to judge.
n=$((n + 1))
cli "m$n" "$OV" run --store memory --format in-toto -q --fail-fast "$P"
judge on "--fail-fast right before DIR" "m$n"

refused "OSS_VERDICT_FAIL_FAST=maybe" OSS_VERDICT_FAIL_FAST env OSS_VERDICT_FAIL_FAST=maybe "$OV" run
refused "OSS_VERDICT_FAIL_FAST=2" OSS_VERDICT_FAIL_FAST env OSS_VERDICT_FAIL_FAST=2 "$OV" run
refused "OSS_VERDICT_FAIL_FAST set but empty" OSS_VERDICT_FAIL_FAST env OSS_VERDICT_FAIL_FAST= "$OV" run
refused "--fail-fast=maybe" --fail-fast "$OV" run --fail-fast=maybe
[ ! -e "$W/refused-run-ran-a-check" ] || fail "a refused run ran a check"
finish
