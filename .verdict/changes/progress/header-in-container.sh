#!/bin/sh
# The header inside a size-limited container shows the container's limits,
# not the host's or the Docker VM's. The repository's CLI is built for
# Linux in rust:1.85.1-bookworm (in its own container, limited to 4 CPUs
# and 3 GB, with its cargo home and target in target/linux-sched/ of the
# repository, the Linux build the scheduling scenarios use too; cargo's
# target/ is git-ignored), then run as a non-root user, without network, in
# containers limited with `--cpus 2 --memory 4g` and with `--cpus 1
# --memory 1g` (box.sh), on five checks that each sleep 2 s, under a
# contract that says `parallel = true`:
#  1. --cpus 2 --memory 4g, default jobs: the header says 5 checks, 2 at a
#     time, 2 CPUs and 4 GiB of memory; checks wait, so the summary gives
#     the waiting total and mentions CPUs;
#  2. the same container, --jobs 3: 5 checks, 3 at a time, 2 CPUs, 4 GiB;
#  3. --cpus 1 --memory 1g, default jobs: 5 checks, 1 at a time, 1 CPU,
#     1 GiB; the summary gives the waiting total and mentions CPUs.
# Read as progress.py says (--header, --summary); every run must accept.
# The script is run again holding the scenarios' docker lock (run.py), so
# only one scenario at a time uses the Docker VM. Each container has a name
# made for this run (ovprogress-<time>-<pid>-<what>), is started with --rm
# and is removed by that name when the script ends; no other container,
# image or volume is touched. It prints what available_parallelism and the
# cgroup files say in the container, for the record.
# Could not run (exit 127) without Docker, when the build container cannot
# start or fetch crates, when the Docker VM has less memory than a
# container's limit, or when Docker does not apply the limits (the
# container's cpu.max and memory.max do not show them).
IMAGE=rust:1.85.1-bookworm
command -v docker >/dev/null 2>&1 || { echo "could not run: no docker on PATH"; exit 127; }
docker info >/dev/null 2>&1 || { echo "could not run: Docker is not running"; exit 127; }
if [ -z "${OVPROGRESS_DOCKER_LOCK:-}" ]; then
  OVPROGRESS_DOCKER_LOCK=1 exec python3 -I "$(dirname "$0")/../../lib/run.py" --lock docker -- sh "$0" "$@"
fi
. "$(dirname "$0")/../../lib/lib.sh"
L="$ROOT/target/linux-sched"
mkdir -p "$L" "$W/box-big" "$W/box-small"
U="$(id -u):$(id -g)"
if [ "$(id -u)" = 0 ]; then U=65534:65534; chmod 0777 "$L"; fi
chmod 0777 "$SCRATCH" "$W/box-big" "$W/box-small"
TAG="ovprogress-$(date +%s)-$$"
BUILD="$TAG-build" BIG="$TAG-2cpu-4g" SMALL="$TAG-1cpu-1g"
# Removed by name when the script ends (lib.sh).
CTRS="$BUILD $BIG $SMALL"
echo "containers: $BUILD, $BIG, $SMALL"

set +e
python3 -I "$LIB/run.py" --limit 2400 --out "$W/build.out" --err "$W/build.err" -- \
  docker run --rm --init --name "$BUILD" --cpus 4 --memory 3g --memory-swap 3g --user "$U" \
  -e HOME=/tmp -e RUSTUP_TOOLCHAIN=1.85.1 -e CARGO_HOME=/l/cargo -e CARGO_TARGET_DIR=/l/target \
  -v "$ROOT:/src:ro" -v "$L:/l" -v "$HERE:/dog:ro" -w /src "$IMAGE" \
  sh -c 'cargo build -q -p oss-verdict-cli && rustc -O -o /l/probe-progress /dog/probe.rs'
BRC=$?
set -e
if [ "$BRC" != 0 ]; then
  tail -c 1500 "$W/build.err"
  if [ "$BRC" = 125 ] || grep -qiE 'failed to (download|get|fetch|load)|could not resolve|network|spurious|timed out|error trying to connect' "$W/build.err"; then
    echo "could not run: the Linux build could not start or fetch its crates (exit $BRC)"; exit 127
  fi
  echo "FAIL: the CLI does not build for Linux in $IMAGE (exit $BRC)"; exit 1
fi
echo "built for Linux: $L/target/debug/oss-verdict"

# box NAME CPUS MEMORY OUT RUN...: run box.sh in a container named NAME,
# limited to CPUS and MEMORY with swap off.
box() {
  bname=$1 bcpus=$2 bmem=$3 bout=$4; shift 4
  set +e
  python3 -I "$LIB/run.py" --limit 300 --out "$bout/docker.out" --err "$bout/docker.err" -- \
    docker run --rm --init --name "$bname" --cpus "$bcpus" --memory "$bmem" --memory-swap "$bmem" --user "$U" \
    --network none -v "$L/target/debug/oss-verdict:/ov:ro" -v "$L/probe-progress:/probe:ro" -v "$HERE:/dog:ro" \
    -v "$bout:/out" "$IMAGE" sh /dog/box.sh "$@"
  XRC=$?
  set -e
  echo "container $bname (--cpus $bcpus --memory $bmem): exit $XRC; $(tr '\n' ';' < "$bout/machine.txt" 2>/dev/null)"
  [ "$XRC" = 0 ] || { echo "could not run: the container failed (exit $XRC): $(head -c 600 "$bout/docker.err")"; exit 127; }
}
# limits OUT CPU_MAX MEMORY_MAX: the container's cgroup shows the limits,
# and the Docker VM has at least that much memory.
limits() {
  grep -qx "cpu.max $2" "$1/machine.txt" && grep -qx "memory.max $3" "$1/machine.txt" \
    || { echo "could not run: Docker did not apply the limits here (want cpu.max $2, memory.max $3)"; exit 127; }
  lt=$(sed -n 's/^memtotal //p' "$1/machine.txt")
  [ "${lt:-0}" -ge "$3" ] \
    || { echo "could not run: the Docker VM has ${lt:-no} bytes of memory, under the container's limit of $3"; exit 127; }
}
# judged OUT RUN WHAT ARGS...: RUN in OUT accepted, and its progress is right.
judged() {
  jout=$1 jrun=$2 jwhat=$3; shift 3
  rc=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["exit"])' "$jout/$jrun.log" 2>/dev/null || echo none)
  echo "$jwhat: exit $rc"
  [ "$rc" = 0 ] || fail "$jwhat: exit $rc, want 0 (accept): $(head -c 600 "$jout/$jrun.err" 2>/dev/null | tr '\n' ' ')"
  python3 -I "$HERE/progress.py" "$jout/$jrun.log" --name "$jwhat" "$@" || FAILED=1
}
SPEC=alpha1=pass:2,bravo2=pass:2,charlie3=pass:2,delta4=pass:2,echo5=pass:2

box "$BIG" 2 4g "$W/box-big" default jobs-3
limits "$W/box-big" "200000 100000" 4294967296
box "$SMALL" 1 1g "$W/box-small" default
limits "$W/box-small" "100000 100000" 1073741824
judged "$W/box-big" default "2 CPUs 4g, default jobs" --checks "$SPEC" --header 5:2:2:4294967296 --summary
judged "$W/box-big" jobs-3 "2 CPUs 4g, --jobs 3" --checks "$SPEC" --header 5:3:2:4294967296
judged "$W/box-small" default "1 CPU 1g, default jobs" --checks "$SPEC" --header 5:1:1:1073741824 --summary
finish
