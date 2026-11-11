#!/bin/sh
# The pair that each fit alone passes by default at 2 CPUs and 2 GiB. In a
# container limited to 2 CPUs and 2 GiB (box.sh `pair`), a crate's
# `cargo test --offline` (its test fills 1200 MiB for 3 s) and `make test`
# (/alloc 1200 MiB for 3 s), under a contract that says `parallel = true`:
# one at a time they fit, together they do not. With neither --jobs nor
# $OSS_VERDICT_JOBS the default is max(1, min(2, floor(2 GiB / 2 GiB))) = 1,
# so they run one after the other, with no OOM kill, and the run accepts
# (exit 0), recording a pass for each, with `jobs` 1 on each piece of
# evidence and no out-of-memory line. Could not run (127) if there was a
# kill: then the run ran them again one at a time, which is the scheduling
# contract's retry-oom, not the default.
. "$(dirname "$0")/linux.sh"
box pair 2 2g 2048 -- pair
expect "$W/pair" pair-default --no-kills --exit 0 --recorded accept --results ob-a=pass,ob-b=pass --jobs 1 --no-oom-line
finish
