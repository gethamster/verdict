#!/bin/sh
# An OOM kill hidden by a pipe is "could not run", not a pass. The check
# `/alloc 1100 3 | cat` has no expect; /alloc is OOM-killed, cat exits 0, so
# sh exits 0, an ordinary pass. In a container limited to 1 CPU and 1 GiB
# (box.sh):
#  1. pipe: that check alone;
#  2. pipe-twice: `/alloc 1100 3 | cat; /alloc 1100 3 | cat` (two kills)
#     behind an optional obligation, beside a mandatory check that passes,
#     run with -q;
#  3. pipe-then-write: the check of 1, which then writes made.txt into the
#     judged files: the out-of-memory line must still be given, since the
#     counter is read before the files are read again;
# and, in a container started with --cgroupns host (its /proc/self/cgroup
# names /docker/<id> and /sys/fs/cgroup is the VM's whole tree, without
# memory.events at its root):
#  4. pipe-host: the check of 1.
# Each run must exit 3, record nothing, and say on one stderr line that the
# machine ran out of memory and how many processes were killed during the
# run (2 in pipe-twice). Could not run (127) if a run had fewer OOM kills
# than that.
. "$(dirname "$0")/linux.sh"
box one 1 1g 1024 -- pipe pipe-twice pipe-then-write
box host 1 1g 1024 --cgroupns host -- pipe-host
expect "$W/one" pipe --kills-min 1 --exit 3 --nothing --oom-line
expect "$W/one" pipe-twice --kills-min 2 --exit 3 --nothing --oom-line
expect "$W/one" pipe-then-write --kills-min 1 --exit 3 --nothing --oom-line
expect "$W/host" pipe-host --kills-min 1 --exit 3 --nothing --oom-line
finish
