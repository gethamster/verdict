#!/bin/sh
# A cargo check whose test binary the kernel OOM-kills is "could not run". In
# a container limited to 1 CPU and 1 GiB (box.sh `cargo`), a crate's one test
# fills 1100 MiB; its tests are built before the run, so the check
# `cargo test --offline` only runs them. The test binary is OOM-killed and
# cargo exits 101, an ordinary fail. A second check, `true`, passes. The
# checks run one at a time (the contract does not say parallel). The run must
# exit 3, record nothing (the store holds no attempt, evidence, verdict,
# verdict obligation or check run, and show finds no verdict), and say on one
# stderr line that the machine ran out of memory and how many processes were
# killed (the rise of the container's memory.events oom_kill during the run;
# expect.py --oom-line). Could not run (127) if no OOM kill happened.
. "$(dirname "$0")/linux.sh"
box one 1 1g 1024 -- cargo
expect "$W/one" cargo --kills-min 1 --exit 3 --nothing --oom-line
finish
