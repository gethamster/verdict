#!/bin/sh
# box.sh CASE...: runs inside a size-limited container started by linux.sh,
# as a non-root user, without network. The CLI under test is /ov, built for
# Linux from the repository; /alloc MIB SECS touches MIB MiB, holds them
# SECS seconds and exits 0 (alloc.c); /probe prints what
# std::thread::available_parallelism says here; this folder is /dog
# (read-only) and /out is where results go.
#
# It first writes /out/machine.json: the container's cgroup (found from
# /proc/self/cgroup and the cgroup2 mount in /proc/self/mountinfo), its
# cpu.max and memory.max, MemTotal, available_parallelism and the user. Then
# each CASE makes its projects in /tmp/w and runs the CLI on them. For each
# run NAME, /out/NAME.out and /out/NAME.err hold its stdout and stderr, and
# /out/NAME.json (rec.py) its exit code, its wall time, this cgroup's
# oom_kill and max counters (memory.events) and /proc/vmstat's oom_kill just
# before and just after it, what its SQLite store holds afterwards and the
# exit code of `show` on it.
#
# BIG (MiB, default 1100) is what an allocation that must be OOM-killed asks
# for: more than a 1 GiB container holds. PAIR (MiB, default 1200) is what
# each check of the parallel pair holds: one fits in 2 GiB, two do not.
set -eu
export HOME=/tmp/h GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/tmp/h/gitconfig GIT_CEILING_DIRECTORIES=/tmp/w \
  CARGO_HOME=/tmp/h/cargo
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE OSS_VERDICT_STORE OSS_VERDICT_SERVER OSS_VERDICT_TENANT \
  OSS_VERDICT_TOKEN OSS_VERDICT_ENV OSS_VERDICT_TRACE_THREAD OSS_VERDICT_ISSUED_BY OSS_VERDICT_JOBS \
  OSS_VERDICT_FAIL_FAST || true
BIG=${BIG:-1100}
PAIR=${PAIR:-1200}
W=/tmp/w
mkdir -p "$HOME" "$W"
: > "$GIT_CONFIG_GLOBAL"
git config --global user.name t
git config --global user.email t@example.com
git config --global init.defaultBranch main

# This process's cgroup v2 folder: its path in /proc/self/cgroup, under the
# cgroup2 mount point, less the mount's own root.
CG=$(python3 -I -c 'import sys
own = [l.split(":", 2)[2].strip() for l in open("/proc/self/cgroup") if l.startswith("0::")][0]
for l in open("/proc/self/mountinfo"):
    left, right = l.split(" - ", 1)
    if right.split()[0] == "cgroup2":
        f = left.split()
        root, mnt = f[3], f[4]
        rel = own[len(root):] if root != "/" and own.startswith(root) else own
        print(mnt.rstrip("/") + ("" if rel == "/" else rel))
        break')
oomk() { awk '$1 == "oom_kill" { print $2 }' "$CG/memory.events"; }
maxev() { awk '$1 == "max" { print $2 }' "$CG/memory.events"; }
vmk() { awk '$1 == "oom_kill" { print $2 }' /proc/vmstat; }
python3 -I /dog/rec.py machine /out/machine.json "$CG" "$(/probe 2>&1 || echo none)"

# contract DIR [TOP]: DIR/.oss-verdict/contract.toml, with the top-level
# line TOP (`parallel = true`) when given, its checks and obligations read
# from stdin.
contract() {
  mkdir -p "$1/.oss-verdict"
  { printf 'project = "p"\nthread = "main"\nversion = 1\n'
    if [ -n "${2:-}" ]; then printf '%s\n' "$2"; fi
    printf '\n'; cat; } > "$1/.oss-verdict/contract.toml"
}
# chk ID RUN: a [[check]] (RUN holds no double quote or backslash).
chk() { printf '[[check]]\nid = "%s"\nrun = "%s"\ntimeout_secs = 240\n\n' "$1" "$2"; }
# obl CHECK [MANDATORY]: an obligation ob-CHECK on CHECK, mandatory unless
# MANDATORY is false.
obl() {
  printf '[[obligation]]\nid = "ob-%s"\nclaim = "%s passes"\nfalsifier = "it fails"\ncheck = "%s"\nmandatory = %s\n\n' \
    "$1" "$1" "$1" "${2:-true}"
}
# plain DIR: a project folder with a README.
plain() { mkdir -p "$1"; echo hello > "$1/README"; }
# commit DIR: make DIR a repository with everything in it committed.
commit() { git -C "$1" init -q; git -C "$1" add -A; git -C "$1" commit -qm c; }
# crate DIR MIB: a Rust crate whose one test fills MIB MiB and holds them
# 3 s, and a Makefile whose `test` does the same through /alloc. Its tests are
# built here, before any run, so a check only runs them; target/ is ignored.
crate() {
  mkdir -p "$1/src"
  printf '[package]\nname = "oomcrate"\nversion = "0.1.0"\nedition = "2021"\n' > "$1/Cargo.toml"
  printf '#[test]\nfn big() {\n    let n: usize = %s << 20;\n    let v = std::hint::black_box(vec![1u8; n]);\n    std::thread::sleep(std::time::Duration::from_secs(3));\n    assert_eq!(v[n - 1], 1);\n}\n' \
    "$2" > "$1/src/lib.rs"
  printf '/target\n' > "$1/.gitignore"
  printf 'test:\n\t/alloc %s 3\n' "$2" > "$1/Makefile"
  (cd "$1" && cargo build --tests --offline -q)
}

GOENV=""
# go NAME DIR STORE [RUN OPTION...]: run the CLI on DIR with the options, as
# run NAME (see the top). STORE is sqlite (a fresh store, $W/NAME.db, into
# which DIR's contract is frozen first) or memory. $GOENV holds VAR=VALUE
# words to run it with.
go() {
  name=$1 dir=$2 kind=$3
  shift 3
  if [ "$kind" = sqlite ]; then
    st="sqlite://$W/$name.db"
    /ov freeze --store "$st" "$dir" > "/out/$name.freeze" 2>&1 \
      || { echo "box: freezing $name failed: $(head -c 600 "/out/$name.freeze")"; exit 2; }
  else
    st=memory
  fi
  printf '%s\n' "/out/$name.stamps" > "$W/log-target"
  k0=$(oomk) m0=$(maxev) v0=$(vmk) t0=$(date +%s.%N)
  set +e
  # $GOENV is split into words on purpose.
  timeout -k 5 300 env $GOENV /ov run --store "$st" "$@" "$dir" > "/out/$name.out" 2> "/out/$name.err"
  rc=$?
  set -e
  t1=$(date +%s.%N) k1=$(oomk) m1=$(maxev) v1=$(vmk)
  src=none
  if [ "$kind" = sqlite ]; then
    set +e
    timeout 60 /ov show --store "$st" "$dir" > "/out/$name.show" 2>&1
    src=$?
    set -e
  fi
  python3 -I /dog/rec.py run "/out/$name.json" "$kind" "$W/$name.db" rc="$rc" t0="$t0" t1="$t1" \
    kill0="$k0" kill1="$k1" max0="$m0" max1="$m1" vm0="$v0" vm1="$v1" show="$src"
  echo "box: $name: exit $rc; oom_kill $k0 -> $k1; vmstat oom_kill $v0 -> $v1"
}

for c in "$@"; do
  case $c in
    cargo)
      # A cargo test whose test binary is OOM-killed: cargo exits 101.
      D="$W/cargo"
      crate "$D" "$BIG"
      { chk test "cargo test --offline"; chk ok "true"; obl test; obl ok; } | contract "$D"
      commit "$D"
      go cargo "$D" sqlite
      ;;
    wrappers)
      # Wrappers that turn the kill into another exit: make (2), Python's
      # subprocess.call (247), `|| exit 1` (1).
      D="$W/wmake"
      mkdir -p "$D"
      printf 'test:\n\t/alloc %s 3\n' "$BIG" > "$D/Makefile"
      { chk c "make test"; obl c; } | contract "$D"
      commit "$D"
      go wrap-make "$D" sqlite
      D="$W/wpy"
      mkdir -p "$D"
      printf 'import subprocess, sys\nsys.exit(subprocess.call(["/alloc", "%s", "3"]))\n' "$BIG" > "$D/wrap.py"
      { chk c "python3 wrap.py"; obl c; } | contract "$D"
      commit "$D"
      go wrap-python "$D" sqlite
      D="$W/wor"
      plain "$D"
      { chk c "/alloc $BIG 3 || exit 1"; obl c; } | contract "$D"
      commit "$D"
      go wrap-or-exit-1 "$D" sqlite
      ;;
    pipe | pipe-host)
      # The kill hidden by a pipe: sh exits 0 and there is no expect.
      D="$W/$c"
      plain "$D"
      { chk c "/alloc $BIG 3 | cat"; obl c; } | contract "$D"
      commit "$D"
      go "$c" "$D" sqlite
      ;;
    pipe-twice)
      # Two kills, behind an optional obligation, beside a mandatory pass;
      # with -q.
      D="$W/pipe-twice"
      plain "$D"
      { chk twice "/alloc $BIG 3 | cat; /alloc $BIG 3 | cat"; chk ok "true"; obl twice false; obl ok; } \
        | contract "$D"
      commit "$D"
      go pipe-twice "$D" sqlite -q
      ;;
    pipe-then-write)
      # A hidden kill, then a check that writes into the judged files.
      D="$W/pipe-then-write"
      plain "$D"
      { chk c "/alloc $BIG 3 | cat; echo x > made.txt"; obl c; } | contract "$D"
      commit "$D"
      go pipe-then-write "$D" sqlite
      ;;
    fail-fast)
      # --fail-fast --jobs 2, under contracts that say parallel = true, so
      # the two checks start together. The kill then comes with checks at
      # once, so the run runs them again one at a time, with fail-fast.
      # 1: the mandatory check that fails is the one whose child was killed
      # (make exits 2), beside a 20 s check; it is first in the contract, so
      # alone it fails again and the 20 s check never starts. 2: a child of
      # an optional check is killed and that check goes on for 20 s; a
      # mandatory check fails on its own after 2 s. Alone, the optional
      # check runs to its end (its child killed again), then the other fails.
      # The 20 s check appends "ID start" to /out/NAME.marks before its
      # sleep and "ID end" after it, so the marks say how often it started
      # and how often it ran to its end.
      D="$W/ff-killed-fails"
      mkdir -p "$D"
      printf 'test:\n\t/alloc %s 3\n' "$BIG" > "$D/Makefile"
      { chk breaker "make test"; chk slow "echo slow start >> /out/ff-killed-fails.marks; sleep 20; echo slow end >> /out/ff-killed-fails.marks"; obl breaker; obl slow; } | contract "$D" 'parallel = true'
      commit "$D"
      go ff-killed-fails "$D" sqlite --fail-fast --jobs 2
      D="$W/ff-other-fails"
      plain "$D"
      { chk oomer "/alloc $BIG 3 | cat; echo oomer start >> /out/ff-other-fails.marks; sleep 20; echo oomer end >> /out/ff-other-fails.marks"; chk breaker "sleep 2; exit 1"; obl oomer false; obl breaker; } \
        | contract "$D" 'parallel = true'
      commit "$D"
      go ff-other-fails "$D" sqlite --fail-fast --jobs 2
      ;;
    earlier-oom)
      # An OOM kill in this container before the run, then a run with an
      # ordinary failing check and no kill.
      /alloc "$BIG" 1 > /dev/null 2>&1 || true
      D="$W/earlier-oom"
      plain "$D"
      { chk ok "true"; chk bad "exit 1"; obl ok; obl bad; } | contract "$D"
      commit "$D"
      go earlier-oom "$D" sqlite
      ;;
    pressure)
      # Close to the limit without a kill: a check fills the page cache with
      # a file it writes (flushed to disk, so its pages can be reclaimed)
      # and reads, outside the judged files, then holds PRESSURE MiB
      # (default 600) of its own while the kernel reclaims the cache.
      D="$W/pressure"
      plain "$D"
      { chk heavy "dd if=/dev/zero of=/tmp/w/cache bs=1M count=600 conv=fsync status=none; cat /tmp/w/cache > /dev/null; /alloc ${PRESSURE:-600} 2; cat /tmp/w/cache > /dev/null"; obl heavy; } \
        | contract "$D"
      commit "$D"
      go pressure "$D" sqlite
      ;;
    bystander)
      # A run that waits, in its check, while another container OOMs:
      # waits touches /out/bystander.go, then passes once /out/victim.done
      # appears (within 120 s); an optional check fails.
      D="$W/bystander"
      plain "$D"
      { chk waits "/dog/await.sh /out/bystander.go /out/victim.done 120"; chk optfail "exit 1"; obl waits; obl optfail false; } \
        | contract "$D"
      commit "$D"
      go bystander "$D" sqlite
      ;;
    victim)
      # Not oss-verdict: three allocations, each OOM-killed in this
      # container; /out/victim.kills gets this cgroup's oom_kill before and
      # after.
      k0=$(oomk)
      for i in 1 2 3; do /alloc 400 1 > /dev/null 2>&1 || true; done
      echo "$k0 $(oomk)" > /out/victim.kills
      echo "box: victim: oom_kill $k0 -> $(oomk)"
      ;;
    jobs:*)
      # Eight checks that each log their start and end (box-stamp.sh) around a
      # 3 s sleep, under a contract that says parallel = true, so the log
      # shows how many ran at once. jobs:default,
      # jobs:flag:N (--jobs N) or jobs:env:N ($OSS_VERDICT_JOBS=N).
      D="$W/jobs"
      if [ ! -d "$D" ]; then
        mkdir -p "$D"
        for j in 1 2 3 4 5 6 7 8; do chk "j$j" "/dog/box-stamp.sh j$j 3"; done > "$W/jobs-checks"
        for j in 1 2 3 4 5 6 7 8; do obl "j$j"; done > "$W/jobs-obligations"
        cat "$W/jobs-checks" "$W/jobs-obligations" | contract "$D" 'parallel = true'
        commit "$D"
      fi
      spec=${c#jobs:}
      case $spec in
        default) go jobs-default "$D" memory ;;
        flag:*) go "jobs-flag-${spec#flag:}" "$D" memory --jobs "${spec#flag:}" ;;
        env:*) GOENV="OSS_VERDICT_JOBS=${spec#env:}"; go "jobs-env-${spec#env:}" "$D" memory; GOENV="" ;;
        *) echo "box: unknown jobs run $spec"; exit 2 ;;
      esac
      ;;
    pair)
      # cargo test and make test, each holding PAIR MiB for 3 s, under a
      # contract that says parallel = true: one at a time they fit, together
      # they do not. Default jobs.
      D="$W/pair"
      crate "$D" "$PAIR"
      { chk a "cargo test --offline"; chk b "make test"; obl a; obl b; } | contract "$D" 'parallel = true'
      commit "$D"
      go pair-default "$D" sqlite
      ;;
    *)
      echo "box: unknown case $c"
      exit 2
      ;;
  esac
done
