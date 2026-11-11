#!/bin/sh
# Optional, efficiency. With a warm Dagger cache, a default run of this
# repository's CLI re-judges a fresh clone of the repository against its own
# .oss-verdict/contract.toml, which says `parallel = true` (--store memory),
# in at most half the time a --jobs 1 run takes on the same machine and
# cache. After one untimed warm-up, it times two default runs and two
# --jobs 1 runs, alternating, and compares the faster of each; every run
# must accept. Both times are printed. A bar relative to --jobs 1 means the
# same on any machine; how far below it a run gets depends on how many CPUs
# the Dagger engine has.
# Needs the Dagger CLI on PATH and a running Docker. Without them, or when
# the warm-up cannot complete on this machine (exit 3, 4 or stuck), it exits
# 127: could not run, which says nothing about the work. The clone and the
# runs' output are in a fresh scratch folder under $TMPDIR (else /tmp),
# removed when the script ends; every run holds the scenarios' timing lock
# (../../lib/run.py).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../.." && pwd)
LIB="$ROOT/.oss-verdict/lib"
cd "$ROOT"
OV="$ROOT/target/debug/oss-verdict"
cargo build -q -p oss-verdict-cli >/dev/null 2>&1 || { echo "FAIL: the CLI does not build"; exit 1; }
"$OV" --version >/dev/null 2>&1 || true
command -v dagger >/dev/null 2>&1 || { echo "could not run: no Dagger CLI on PATH"; exit 127; }
docker info >/dev/null 2>&1 || { echo "could not run: Docker is not running"; exit 127; }
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE || true
for v in $(env | sed -n 's/^\(OSS_VERDICT_[A-Za-z0-9_]*\)=.*/\1/p'); do unset "$v"; done
SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/oss-verdict-scenario-XXXXXX")
W=$(cd "$SCRATCH" && pwd -P)
trap 'rm -rf "$SCRATCH"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
git clone -q "$ROOT" "$W/clone" || { echo "could not run: cloning the repository failed"; exit 127; }

# judge NAME [OPTION...]: judge the clone with these run options, holding the
# timing lock. Sets RC and SECS.
judge() {
  jname=$1; shift
  set +e
  python3 -I "$LIB/run.py" --lock timing --limit 3000 --out "$W/$jname.out" --err "$W/$jname.err" \
    --time "$W/$jname.time" -- "$OV" run "$@" --store memory -q "$W/clone"
  RC=$?
  set -e
  SECS=$(cat "$W/$jname.time" 2>/dev/null || echo 9999)
  echo "$jname: exit $RC in ${SECS}s"
}
tailerr() { tail -c 600 "$W/$1.err" | tr '\n' ' '; }
# timed NAME [OPTION...]: a timed run, which must accept.
timed() {
  judge "$@"
  [ "$RC" = 0 ] || { echo "FAIL: $1 did not accept (exit $RC): $(tailerr "$1")"; exit 1; }
}
# faster A B: the smaller of two times.
faster() { awk -v a="$1" -v b="$2" 'BEGIN { print (a + 0 < b + 0) ? a : b }'; }

judge warm-up
case $RC in
  0) ;;
  1 | 2) echo "FAIL: the repository's own contract did not accept the clone (exit $RC): $(tailerr warm-up)"; exit 1 ;;
  *) echo "could not run: the warm-up run did not complete on this machine (exit $RC): $(tailerr warm-up)"; exit 127 ;;
esac
timed default-1
d1=$SECS
timed jobs-1-first --jobs 1
s1=$SECS
timed default-2
d2=$SECS
timed jobs-1-second --jobs 1
s2=$SECS
d=$(faster "$d1" "$d2")
s=$(faster "$s1" "$s2")
echo "faster default run: ${d}s; faster --jobs 1 run: ${s}s; ratio $(awk -v d="$d" -v s="$s" 'BEGIN { printf "%.2f", d / s }')"
awk -v d="$d" -v s="$s" 'BEGIN { exit !(d + 0 <= 0.5 * s) }' \
  || { echo "FAIL: the default run took ${d}s, more than half the --jobs 1 run's ${s}s"; exit 1; }
echo "PASS"
