#!/bin/sh
# A wrapper that turns an OOM kill into an ordinary exit code is "could not
# run". In one container limited to 1 CPU and 1 GiB (box.sh `wrappers`),
# three runs one after another, each with one check whose child /alloc asks
# for 1100 MiB and is OOM-killed:
#  - `make test` (make exits 2);
#  - `python3 wrap.py`, which returns subprocess.call's code (247);
#  - `/alloc 1100 3 || exit 1` (1).
# Each run must exit 3, record nothing, and say on one stderr line that the
# machine ran out of memory and how many processes were killed during that
# run (its own rise of the counter, not the container's total, which grows
# run by run). Could not run (127) if a run had no OOM kill.
. "$(dirname "$0")/linux.sh"
box one 1 1g 1024 -- wrappers
for r in wrap-make wrap-python wrap-or-exit-1; do
  expect "$W/one" "$r" --kills-min 1 --exit 3 --nothing --oom-line
done
finish
