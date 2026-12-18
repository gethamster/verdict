#!/bin/sh
# With --fail-fast, a failing check behind only an optional obligation never
# stops the run. It fails after 0.2 s, beside a mandatory check that passes
# after 2 s and one that passes at once, under a contract that says
# `parallel = true`. With the default number of jobs and with --jobs 1
# (where the failing check runs first), the run accepts (exit 0), every check's evidence is weighed (the failing one contradicts its
# optional obligation, the slow one passed, so it ran to its end), and the
# verdict says nothing about stopping early.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/more.sh"
P="$W/p"; mkdir -p "$P"
contract "$P" p 'parallel = true' <<'EOF'
[[check]]
id = "opt-fails"
run = "sleep 0.2; exit 1"

[[check]]
id = "mand-slow"
run = "sleep 2"

[[check]]
id = "mand-quick"
run = "true"

[[obligation]]
id = "opt"
claim = "opt-fails passes"
falsifier = "it fails"
check = "opt-fails"
mandatory = false

[[obligation]]
id = "slow"
claim = "mand-slow passes"
falsifier = "it fails"
check = "mand-slow"

[[obligation]]
id = "quick"
claim = "mand-quick passes"
falsifier = "it fails"
check = "mand-quick"
EOF
commit "$P"
# accepts NAME: run NAME accepted, weighing every check, and stopped nothing.
accepts() {
  echo "$1: exit $RC in ${SECS}s: $(cerr "$1")"
  if [ "$RC" != 0 ]; then
    fail "$1: exit $RC, want 0 (accept)"
    return 0
  fi
  verdict "$W/$1.out" --name "$1" --decision accept --ob opt=contradicted:1 --ob slow=supported:1 \
    --ob quick=supported:1 --checks mand-quick,mand-slow,opt-fails --result opt-fails=fail \
    --result mand-slow=pass --result mand-quick=pass --no-stop
}
cli fail-fast "$OV" run --fail-fast --store memory --format in-toto -q "$P"
accepts fail-fast
cli fail-fast-jobs-1 "$OV" run --fail-fast --jobs 1 --store memory --format in-toto -q "$P"
accepts fail-fast-jobs-1
finish
