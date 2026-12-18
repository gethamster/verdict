#!/bin/sh
# The header. Without -q, `oss-verdict run` prints one line on stderr before
# any check starts, and before any line naming a check, giving the number of
# checks it will run, how many run at once, and the machine size: the CPUs
# it sees and the memory it sees. The wording is free; progress.py reads the
# count beside the word "check", the count beside "CPU", another count for
# how many run at once, and a memory size with a unit (see progress.py).
# Five checks, named by six obligations (two name the same check, which
# runs once, so the count is 5). The machine figures are what machine.py
# says: available_parallelism's CPUs, and the cgroup memory limit if there
# is one below the system total, else the system total. Runs: --jobs 3,
# $OSS_VERDICT_JOBS=2, --jobs 1, and the default (where only the count of
# checks and the machine figures are read, since how many run at once then
# depends on the CPUs). The container case is header-in-container.sh.
# The scenario contract says `parallel = true`, so --jobs decides how many
# checks run at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
P="$W/p"; mkdir -p "$P"
{
  marked alpha1 0.5
  marked bravo2 0.5
  marked charlie3 0.5
  marked delta4 0.5
  marked echo5 0.5
  printf '[[obligation]]\nid = "alpha1-again"\nclaim = "alpha1 passes, seen again"\nfalsifier = "it fails"\ncheck = "alpha1"\n\n'
} | contract "$P" p 'parallel = true'
commit "$P"
SPEC=alpha1=pass:0.5,bravo2=pass:0.5,charlie3=pass:0.5,delta4=pass:0.5,echo5=pass:0.5
set -- $(python3 -I "$HERE/machine.py")
CPUS=$2 MEM=$4
echo "this machine, as machine.py sees it: $CPUS CPUs, $MEM bytes of memory"

timed jobs-3 "$OV" run --jobs 3 --store memory "$P"
[ "$RC" = 0 ] || fail "--jobs 3: exit $RC, want 0 (accept) $(cerr jobs-3)"
progress jobs-3 --checks "$SPEC" --header "5:3:$CPUS:$MEM"

timed env-2 env OSS_VERDICT_JOBS=2 "$OV" run --store memory "$P"
[ "$RC" = 0 ] || fail "OSS_VERDICT_JOBS=2: exit $RC, want 0 (accept) $(cerr env-2)"
progress env-2 --checks "$SPEC" --header "5:2:$CPUS:$MEM"

timed jobs-1 "$OV" run --jobs 1 --store memory "$P"
[ "$RC" = 0 ] || fail "--jobs 1: exit $RC, want 0 (accept) $(cerr jobs-1)"
progress jobs-1 --checks "$SPEC" --header "5:1:$CPUS:$MEM"

timed default "$OV" run --store memory "$P"
[ "$RC" = 0 ] || fail "default jobs: exit $RC, want 0 (accept) $(cerr default)"
progress default --checks "$SPEC" --header "5:-:$CPUS:$MEM"
finish
