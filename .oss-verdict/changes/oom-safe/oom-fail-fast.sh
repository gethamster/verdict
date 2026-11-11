#!/bin/sh
# With --fail-fast the OOM check still wins: a run in which a process was
# OOM-killed is "could not run" even when a mandatory check failed and
# stopped the others. In a container limited to 1 CPU and 1 GiB, with
# --fail-fast --jobs 2, under contracts that say `parallel = true` so the
# two checks start together (box.sh `fail-fast`):
#  1. ff-killed-fails: the mandatory check `make test` fails because its
#     child (1100 MiB) is OOM-killed, beside a mandatory `sleep 20`;
#  2. ff-other-fails: an optional check's child is OOM-killed
#     (`/alloc 1100 3 | cat; sleep 20`), then a mandatory check fails on its
#     own after 2 s (`sleep 2; exit 1`).
# In both, fail-fast stops the other check. The kill came with checks at
# once, so the run then runs the checks again one at a time, with fail-fast,
# and memory runs out again (at least two kills in all, one per attempt).
# The 20 s check marks its start and its end (box.sh), which shows what
# fail-fast stopped:
#  1. `sleep 20` started once and never ended: the first attempt stopped
#     it, and in the second `make test`, first in the contract, failed
#     again and stopped the run before it started;
#  2. the optional check started twice and ended once: the first attempt
#     stopped it in its 20 s, and the second, one at a time, ran it to its
#     end (its child killed again) before the mandatory one failed.
# Each run must exit 3, record nothing and give the out-of-memory line, with
# the kills of its last attempt (1). Could not run (127) if a run had fewer
# than two OOM kills.
. "$(dirname "$0")/linux.sh"
box one 1 1g 1024 -- fail-fast
expect "$W/one" ff-killed-fails --kills-min 2 --exit 3 --marks slow.start=1,slow.end=0 --nothing --oom-line --line-kills 1
expect "$W/one" ff-other-fails --kills-min 2 --exit 3 --marks oomer.start=2,oomer.end=1 --nothing --oom-line --line-kills 1
finish
