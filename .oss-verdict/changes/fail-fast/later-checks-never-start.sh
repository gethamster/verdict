#!/bin/sh
# With --jobs 1 --fail-fast, checks after the failing mandatory one never
# start. Four checks, in this order, each write a marker as their first act:
# one passes, the second fails behind a mandatory obligation, the third and
# fourth (the fourth behind an optional obligation) would pass. The run
# rejects (exit 1); the first two markers appear and the last two never do;
# evidence is recorded for the first two checks only; the last two
# obligations are unknown with no evidence; and the verdict says the run
# stopped early, naming the last two checks and not the first. Control: the
# same contract with --jobs 1 and no --fail-fast writes all four markers.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
# project N: a project whose checks write markers $W/mN-<check>.
project() {
  d="$W/p$1"; mkdir -p "$d"
  contract "$d" <<EOF
[[check]]
id = "ran-first"
run = "touch $W/m$1-ran-first"

[[check]]
id = "fails-second"
run = "touch $W/m$1-fails-second; exit 1"

[[check]]
id = "never-third"
run = "touch $W/m$1-never-third"

[[check]]
id = "never-fourth"
run = "touch $W/m$1-never-fourth; sleep 0.2"

[[obligation]]
id = "o-first"
claim = "ran-first passes"
falsifier = "it fails"
check = "ran-first"

[[obligation]]
id = "o-second"
claim = "fails-second passes"
falsifier = "it fails"
check = "fails-second"

[[obligation]]
id = "o-third"
claim = "never-third passes"
falsifier = "it fails"
check = "never-third"

[[obligation]]
id = "o-fourth"
claim = "never-fourth passes"
falsifier = "it fails"
check = "never-fourth"
mandatory = false
EOF
  commit "$d"
}
# markers N: which of project N's markers exist.
markers() {
  out=""
  for c in ran-first fails-second never-third never-fourth; do
    [ -e "$W/m$1-$c" ] && out="$out $c"
  done
  echo "${out# }"
}
project 1
project 2
cli ff "$OV" run --jobs 1 --fail-fast --store memory --format in-toto -q "$W/p1"
sleep 1
got=$(markers 1)
echo "--jobs 1 --fail-fast: exit $RC in ${SECS}s; markers: ${got:-none}: $(cerr ff)"
[ "$RC" = 1 ] || fail "--jobs 1 --fail-fast: exit $RC, want 1 (reject)"
[ "$got" = "ran-first fails-second" ] \
  || fail "--jobs 1 --fail-fast: the checks that started were [${got}], want [ran-first fails-second]"
if [ "$RC" = 1 ]; then
  verdict "$W/ff.out" --name "--jobs 1 --fail-fast" --decision reject --ob o-first=supported:1 \
    --ob o-second=contradicted:1 --ob o-third=unknown:0 --ob o-fourth=unknown:0 \
    --checks ran-first,fails-second --result ran-first=pass --result fails-second=fail \
    --stopped never-third,never-fourth --ran ran-first
fi
cli control "$OV" run --jobs 1 --store memory --format in-toto -q "$W/p2"
got=$(markers 2)
echo "--jobs 1 without --fail-fast (control): exit $RC in ${SECS}s; markers: ${got:-none}"
[ "$RC" = 1 ] || fail "control: exit $RC, want 1 (reject) $(cerr control)"
[ "$got" = "ran-first fails-second never-third never-fourth" ] \
  || fail "control: the checks that started were [${got}], want all four (the markers do not work)"
finish
