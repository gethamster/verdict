# Shared setup for the scenarios that run in Linux containers. Sourced by
# each one; it finds the repository from the scenario's own path.
#
# Needs Docker whose VM runs cgroup v2 and the rust:1.85.1-bookworm image
# (pulled if missing), in the VM's own architecture. The script is run again
# holding the scenarios' docker lock (run.py), so only one scenario at a
# time uses the Docker VM's memory, and each container waits until the VM
# has the memory it will use plus 1.5 GiB available (room), for up to 20
# minutes. The repository's CLI is built for Linux in a container
# (4 CPUs, 3 GB) into target/linux-sched/ of the repository (cargo's target/
# is git-ignored; the scheduling contract's scenarios make the same build
# there, and the docker lock keeps the two apart), with the alloc tool (alloc.c) and the
# available_parallelism probe (probe.rs), cached there between scripts.
# Results go to a fresh scratch folder under $TMPDIR (else /tmp), removed
# when the script ends. Each scenario container has a name made for this run
# (ovoom-<time>-<pid>-<what>), is started with --rm and --init, limited in
# CPUs and memory with swap off (--memory-swap equal to --memory), runs as
# this user (never root) without network, and is removed by that name when
# the script ends. No other container, image or volume is touched.
#
# Could not run (exit 127) without Docker, when the build container cannot
# start or fetch crates, when Docker does not apply the limits (the
# container's cpu.max and memory.max do not show them), when the VM never has
# the room, or when a scenario does not happen as it must (expect.py).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../.." && pwd)
LIB="$ROOT/.oss-verdict/lib"
cd "$ROOT"
IMAGE=rust:1.85.1-bookworm
command -v docker >/dev/null 2>&1 || { echo "could not run: no docker on PATH"; exit 127; }
docker info >/dev/null 2>&1 || { echo "could not run: Docker is not running"; exit 127; }
if [ -z "${OVOOM_DOCKER_LOCK:-}" ]; then
  OVOOM_DOCKER_LOCK=1 exec python3 -I "$LIB/run.py" --lock docker -- sh "$0" "$@"
fi
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE OSS_VERDICT_STORE OSS_VERDICT_SERVER OSS_VERDICT_TENANT \
  OSS_VERDICT_TOKEN OSS_VERDICT_ENV OSS_VERDICT_TRACE_THREAD OSS_VERDICT_ISSUED_BY OSS_VERDICT_JOBS \
  OSS_VERDICT_FAIL_FAST || true
SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/oss-verdict-scenario-XXXXXX")
# The same folder with links resolved, as Docker mounts it.
W=$(cd "$SCRATCH" && pwd -P)
chmod 0777 "$W"
BIG=1100
PAIR=1200
L="$ROOT/target/linux-sched"
mkdir -p "$L"
U="$(id -u):$(id -g)"
if [ "$(id -u)" = 0 ]; then U=65534:65534; chmod 0777 "$L"; fi
TAG="ovoom-$(date +%s)-$$"
NAMES=""
trap 'for n in $NAMES; do docker rm -f "$n" >/dev/null 2>&1 || true; done; rm -rf "$SCRATCH"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

FAILED=0
UNRUN=0
fail() { echo "FAIL: $*"; FAILED=1; }
# finish: PASS, or exit 1 after a FAIL, or 127 when a scenario did not happen
# and nothing failed.
finish() {
  if [ "$FAILED" != 0 ]; then exit 1; fi
  if [ "$UNRUN" != 0 ]; then echo "could not run: a scenario did not happen as it must (above)"; exit 127; fi
  echo "PASS"
}
# expect OUT NAME EXPECTATION...: judge run NAME in OUT (expect.py).
expect() {
  set +e
  python3 -I "$HERE/expect.py" "$@"
  erc=$?
  set -e
  case $erc in
    0) ;;
    127) UNRUN=1 ;;
    *) FAILED=1 ;;
  esac
}

# room MIB: wait until the Docker VM has MIB MiB available (MemAvailable)
# beyond a 1.5 GiB margin, for up to 20 minutes, else could not run.
room() {
  rneed=$(($1 + 1536)) ri=0
  while :; do
    ri=$((ri + 1))
    rname="$TAG-mem-$ri"
    NAMES="$NAMES $rname"
    ravail=$(docker run --rm --name "$rname" --network none --user "$U" "$IMAGE" \
      awk '/^MemAvailable:/ { print int($2 / 1024) }' /proc/meminfo 2>/dev/null || echo 0)
    [ "${ravail:-0}" -ge "$rneed" ] && return 0
    [ "$ri" -lt 80 ] || { echo "could not run: the Docker VM has had under $rneed MiB available for 20 minutes (now ${ravail} MiB)"; exit 127; }
    echo "waiting for room: the Docker VM has ${ravail} MiB available, want $rneed"
    sleep 15
  done
}

# Build the repository's CLI for Linux, and the tools.
room 3072
NAMES="$NAMES $TAG-build"
set +e
python3 -I "$LIB/run.py" --limit 2400 --out "$W/build.out" --err "$W/build.err" -- \
  docker run --rm --init --name "$TAG-build" --cpus 4 --memory 3g --memory-swap 3g --user "$U" \
  -e HOME=/tmp -e RUSTUP_TOOLCHAIN=1.85.1 -e CARGO_HOME=/l/cargo -e CARGO_TARGET_DIR=/l/target \
  -v "$ROOT:/src:ro" -v "$L:/l" -v "$HERE:/dog:ro" -w /src "$IMAGE" \
  sh -c 'cargo build -q -p oss-verdict-cli && rustc -O -o /l/probe /dog/probe.rs && gcc -O2 -o /l/alloc /dog/alloc.c'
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

# start NAME CPUS MEM [DOCKER-OPTION...] -- CASE...: run box.sh CASE... in a
# container named $TAG-NAME, limited to CPUS and MEM with swap off, with its
# results in $W/NAME. Sets XRC. Does not wait for room; box does.
start() {
  sname=$1 scpus=$2 smem=$3
  shift 3
  sopts=""
  while [ "$1" != -- ]; do sopts="$sopts $1"; shift; done
  shift
  mkdir -p "$W/$sname"
  chmod 0777 "$W/$sname"
  set +e
  # $sopts is split into words on purpose.
  python3 -I "$LIB/run.py" --limit 900 --out "$W/$sname/docker.out" --err "$W/$sname/docker.err" -- \
    docker run --rm --init --name "$TAG-$sname" --cpus "$scpus" --memory "$smem" --memory-swap "$smem" \
    --user "$U" --network none $sopts -e BIG="$BIG" -e PAIR="$PAIR" \
    -v "$L/target/debug/oss-verdict:/ov:ro" -v "$L/alloc:/alloc:ro" -v "$L/probe:/probe:ro" \
    -v "$HERE:/dog:ro" -v "$W/$sname:/out" "$IMAGE" sh /dog/box.sh "$@"
  XRC=$?
  set -e
}
# checked NAME CPUS MEM: the container NAME ran box.sh to its end and its
# cgroup shows the limits CPUS and MEM (else could not run). Prints what it
# said and what it saw.
checked() {
  echo "container $TAG-$1 (--cpus $2 --memory $3): exit $XRC"
  sed 's/^/  /' "$W/$1/docker.out" 2>/dev/null | tail -n 40
  [ "$XRC" = 0 ] || { echo "could not run: the container failed (exit $XRC): $(tail -c 800 "$W/$1/docker.err")"; exit 127; }
  python3 -I -c 'import json, sys
m = json.load(open(sys.argv[1]))
units = {"m": 1 << 20, "g": 1 << 30}
mem = int(sys.argv[3][:-1]) * units[sys.argv[3][-1]]
cpu = "%d 100000" % (float(sys.argv[2]) * 100000)
print("  machine: available_parallelism %s, cpu.max %s, memory.max %s, MemTotal %s, uid %s, cgroup %s"
      % (m["cpus"], m["cpu.max"], m["memory.max"], m["memtotal"], m["uid"], m["proc_self_cgroup"]))
if m["cpu.max"] != cpu or m["memory.max"] != str(mem) or m["memory.swap.max"] not in ("0", None) or m["uid"] == 0:
    print("could not run: Docker did not apply the limits (want cpu.max %s, memory.max %s, no swap, not root)" % (cpu, mem))
    sys.exit(127)' "$W/$1/machine.json" "$2" "$3"
}
# box NAME CPUS MEM NEED [DOCKER-OPTION...] -- CASE...: wait for NEED MiB
# of room, run the container (start) and check it (checked). Its results are
# in $W/NAME.
box() {
  bname=$1 bcpus=$2 bmem=$3
  room "$4"
  shift 4
  NAMES="$NAMES $TAG-$bname"
  start "$bname" "$bcpus" "$bmem" "$@"
  checked "$bname" "$bcpus" "$bmem"
}
