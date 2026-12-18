#!/bin/sh
# Running out of memory with checks at once is retried one at a time. In
# Linux containers (linux.sh, box.sh), under contracts with `parallel = true`
# run with --jobs 2, swap off, as a non-root user:
#  1. retry-jobs-2, 2 CPUs and 2 GiB: cargo test and make test, each holding
#     1200 MiB for 3 s. Together one is OOM-killed (at least one kill during
#     the run); the run then runs them one at a time and accepts (exit 0),
#     recording one attempt, a pass for each and one verdict, accept, with
#     `jobs` 1 on each piece of evidence; some stderr line holds `memory` and
#     `one at a time` (any case). Main exits 3 and records nothing.
#  2. still-jobs-2, 1 CPU and 1 GiB: a check holding 1100 MiB beside `true`.
#     It is killed together and again alone (at least two kills during the
#     run); the run exits 3, records nothing, some stderr line holds `memory`,
#     and no stderr line holds `--jobs` (they already ran one at a time).
#     Main kills once and exits 3.
#  3. serial-jobs-2, the same checks under a contract without `parallel`: they
#     ran one at a time from the start, so there is no second attempt: exactly
#     one kill, exit 3, nothing recorded, a stderr line holding `memory`.
. "$(dirname "$0")/linux.sh"
box pair 2 2g 2048 -- retry
expect "$W/pair" retry-jobs-2 --kills-min 1 --exit 0 --recorded accept --results ob-a=pass,ob-b=pass --jobs 1 \
  --says 'memory.*one at a time|one at a time.*memory'
box small 1 1g 1024 -- retry-still no-retry
expect "$W/small" still-jobs-2 --kills-min 1 --kills-atleast 2 --exit 3 --nothing --says 'memory' --not-says='--jobs'
expect "$W/small" serial-jobs-2 --kills-min 1 --kills-max 1 --exit 3 --nothing --says 'memory'
finish
