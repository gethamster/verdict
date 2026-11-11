#!/bin/sh
# The default number of jobs follows memory as well as CPUs: with neither
# --jobs nor $OSS_VERDICT_JOBS it is max(1, min(CPUs, floor(memory / 2 GiB))),
# where CPUs is what available_parallelism says and memory is the lowest of
# the cgroup v2 memory.max values on the run's cgroup and its parents, the
# cgroup v1 limit and physical memory. An explicit --jobs or
# $OSS_VERDICT_JOBS is used as given, whatever the memory.
# Measured in containers of several sizes, under a contract that says
# `parallel = true`, on eight checks that each log
# their start and end around a 3 s sleep (box.sh `jobs`, box-stamp.sh), as the
# most checks that ran at once; every run must accept (at-once.py):
#   1 CPU 1 GiB -> 1;  1 CPU 2 GiB -> 1;  2 CPUs 2 GiB -> 1;  2 CPUs 4 GiB -> 2;
#   4 CPUs 8 GiB -> 4;  8 CPUs 7 GiB -> 3;
#   8 CPUs 32 GiB -> min(8, floor(MemTotal / 2 GiB)) (6 on a 12 GiB VM): the
#     limit is above the VM's memory, so physical memory counts;
#   2 CPUs 2 GiB with --cgroupns host (its cgroup is /docker/<id>, read on its
#     path, not at /sys/fs/cgroup) -> 1.
# Each default must also be what the container's own figures give
# (machine.json). Explicit settings win: 2 CPUs 2 GiB with --jobs 2 -> 2 and
# with $OSS_VERDICT_JOBS=3 -> 3; 8 CPUs 7 GiB with --jobs 8 -> 8 and with
# $OSS_VERDICT_JOBS=5 -> 5. The concurrency is read from the checks' own
# start and end times. Could not run (127) if the VM has fewer than 8 CPUs.
. "$(dirname "$0")/linux.sh"
judge() { python3 -I "$HERE/at-once.py" "$@" || FAILED=1; }
box 1c1g 1 1g 512 -- jobs:default
judge "$W/1c1g" jobs-default 1 --formula
box 1c2g 1 2g 512 -- jobs:default
judge "$W/1c2g" jobs-default 1 --formula
box 2c2g 2 2g 512 -- jobs:default jobs:flag:2 jobs:env:3
judge "$W/2c2g" jobs-default 1 --formula
judge "$W/2c2g" jobs-flag-2 2
judge "$W/2c2g" jobs-env-3 3
box 2c4g 2 4g 512 -- jobs:default
judge "$W/2c4g" jobs-default 2 --formula
box 4c8g 4 8g 512 -- jobs:default
judge "$W/4c8g" jobs-default 4 --formula
box 8c7g 8 7g 512 -- jobs:default jobs:flag:8 jobs:env:5
judge "$W/8c7g" jobs-default 3 --formula
judge "$W/8c7g" jobs-flag-8 8
judge "$W/8c7g" jobs-env-5 5
box 8c32g 8 32g 512 -- jobs:default
WANT=$(python3 -I -c 'import json, sys
m = json.load(open(sys.argv[1]))
print(max(1, min(8, min(m["memtotal"], 32 << 30) // (2 << 30))))' "$W/8c32g/machine.json")
judge "$W/8c32g" jobs-default "$WANT" --formula
box 2c2g-host 2 2g 512 --cgroupns host -- jobs:default
judge "$W/2c2g-host" jobs-default 1 --formula
finish
