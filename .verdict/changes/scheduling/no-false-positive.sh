#!/bin/sh
# No false positive: on Linux, where the OOM counter is read, a run without
# an OOM kill in its own cgroup records as before.
# In a container limited to 1 CPU and 1 GiB (box.sh):
#  1. earlier-oom: an allocation is OOM-killed in the container before the
#     run (the counter is above 0 when the run starts); then a run with a
#     check that passes and an ordinary check that fails (`exit 1`), both
#     mandatory, and no kill: it rejects (exit 1), recording a pass and a
#     fail, and no stderr line says out of memory or OOM.
#  2. pressure: a check writes (flushed to disk) and reads a 600 MiB file,
#     so the page cache fills the cgroup, then holds 600 MiB of its own: the
#     cgroup hits its limit (memory.events max rises) and the kernel
#     reclaims the cache, with no kill. It accepts (exit 0), recording a
#     pass, with no such line.
# And an unrelated container on the same VM OOMs while a run waits:
#  3. bystander: a container limited to 1 CPU and 1 GiB runs a check that
#     waits until a second container, limited to 256 MiB (victim), has had
#     three allocations of 400 MiB OOM-killed, beside an optional check that
#     fails. The run accepts (exit 0), recording a pass and a fail, with no
#     such line. The victim's kills show in the bystander's /proc/vmstat
#     (VM-wide), not in its own cgroup's memory.events.
# Could not run (127) if a kill that must happen did not (before the run in
# 1, in the victim, in the VM-wide count in 3), if a run had a kill in its
# own cgroup, or if the cgroup did not hit its limit in 2.
. "$(dirname "$0")/linux.sh"
box one 1 1g 1024 -- earlier-oom pressure
expect "$W/one" earlier-oom --kills-before-min 1 --no-kills --exit 1 --recorded reject \
  --results ob-ok=pass,ob-bad=fail --no-oom-line
expect "$W/one" pressure --no-kills --max-min 1 --exit 0 --recorded accept --results ob-heavy=pass --no-oom-line

# 3: the bystander starts first; once its check runs (bystander.go), the
# victim runs to its end, then victim.done lets the bystander's check pass.
room 1536
NAMES="$NAMES $TAG-bystander $TAG-victim"
mkdir -p "$W/bystander"
chmod 0777 "$W/bystander"
( start bystander 1 1g -- bystander; echo "$XRC" > "$W/bystander.rc" ) &
BPID=$!
i=0
while [ ! -e "$W/bystander/bystander.go" ] && [ "$i" -lt 1800 ]; do sleep 0.1; i=$((i + 1)); done
if [ ! -e "$W/bystander/bystander.go" ]; then
  wait "$BPID" || true
  echo "could not run: the bystander's check never started: $(tail -c 800 "$W/bystander/docker.out" "$W/bystander/docker.err" 2>/dev/null)"
  exit 127
fi
start victim 1 256m -- victim
checked victim 1 256m
touch "$W/bystander/victim.done"
wait "$BPID" || true
XRC=$(cat "$W/bystander.rc" 2>/dev/null || echo none)
checked bystander 1 1g
set -- $(cat "$W/victim/victim.kills" 2>/dev/null || echo 0 0)
echo "victim: OOM kills in its own cgroup: $(($2 - $1))"
[ $(($2 - $1)) -ge 1 ] || { echo "could not run: the victim container had no OOM kill"; UNRUN=1; }
expect "$W/bystander" bystander --vmstat-min 1 --no-kills --exit 0 --recorded accept \
  --results ob-waits=pass,ob-optfail=fail --no-oom-line
finish
