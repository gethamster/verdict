#!/bin/sh
# box.sh RUN...: runs inside a size-limited container (header-in-container.sh),
# as a non-root user. The CLI under test is /ov, built for Linux from the
# repository, /probe prints what available_parallelism says here, this
# folder is /dog (read-only), and /out is where results go. Writes
# /out/machine.txt (the container's cgroup limits, MemTotal in bytes,
# available_parallelism and the user), makes a project of five checks that
# each touch markers and sleep 2 s, under a contract that says `parallel =
# true`, and runs the CLI on it once per RUN, through stamp.py:
#   default    oss-verdict run --store memory DIR
#   jobs-3     oss-verdict run --jobs 3 --store memory DIR
# each with /out/RUN.out, /out/RUN.err and /out/RUN.log.
set -eu
export HOME=/tmp/h GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/tmp/h/gitconfig GIT_CEILING_DIRECTORIES=/tmp/w
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE || true
for v in $(env | sed -n 's/^\(OSS_VERDICT_[A-Za-z0-9_]*\)=.*/\1/p'); do unset "$v"; done
W=/tmp/w
P=$W/p
M=$W/m
mkdir -p "$HOME" "$P/.oss-verdict" "$M"
: > "$GIT_CONFIG_GLOBAL"
git config --global user.name t
git config --global user.email t@example.com
git config --global init.defaultBranch main
{
  echo "cpu.max $(cat /sys/fs/cgroup/cpu.max 2>/dev/null || echo none)"
  echo "memory.max $(cat /sys/fs/cgroup/memory.max 2>/dev/null || echo none)"
  echo "memtotal $(awk '/^MemTotal:/ { printf "%.0f", $2 * 1024 }' /proc/meminfo)"
  echo "available_parallelism $(/probe 2>&1 || echo none)"
  echo "nproc $(nproc)"
  echo "user $(id -u)"
} > /out/machine.txt
{
  printf 'project = "p"\nthread = "main"\nversion = 1\nparallel = true\n\n'
  for c in alpha1 bravo2 charlie3 delta4 echo5; do
    printf '[[check]]\nid = "%s"\nrun = "touch %s/%s.start; sleep 2; touch %s/%s.end"\n\n' "$c" "$M" "$c" "$M" "$c"
    printf '[[obligation]]\nid = "%s"\nclaim = "%s passes"\nfalsifier = "it fails"\ncheck = "%s"\n\n' "$c" "$c" "$c"
  done
} > "$P/.oss-verdict/contract.toml"
git -C "$P" init -q
git -C "$P" add -A
git -C "$P" commit -qm c
for r in "$@"; do
  find "$M" -type f -exec rm -f {} +
  case $r in
    default) opts="" ;;
    jobs-3) opts="--jobs 3" ;;
    *) echo "box.sh: unknown run $r" >&2; exit 2 ;;
  esac
  # $opts is split into words on purpose.
  python3 -I /dog/stamp.py --limit 120 --out "/out/$r.out" --err "/out/$r.err" --log "/out/$r.log" \
    --markers "$M" -- /ov run $opts --store memory "$P" || true
done
