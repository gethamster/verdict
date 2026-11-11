"""machine.py: print "cpus N memory BYTES", the machine size the progress
header must show for a process started here (header.sh).

- CPUs: what Rust's std::thread::available_parallelism returns, which is
  what `oss-verdict run` already uses for its default number of jobs. On
  macOS and other non-Linux systems that is the number of online CPUs. On
  Linux it is the CPUs this process may run on (its affinity), lowered to a
  CPU quota set by a cgroup on its own cgroup or any parent (cpu.max in v2,
  cpu.cfs_quota_us / cpu.cfs_period_us in v1), rounded down and at least 1.
- Memory: the lowest memory limit a cgroup sets on this process's cgroup or
  any parent (memory.max in v2, memory.limit_in_bytes in v1), if any is
  below the system total; else the system total (MemTotal on Linux,
  hw.memsize on macOS).
"""
import os
import subprocess
import sys


def cgroup_paths():
    """{"v2": path} and {"v1:<controller>": path} from /proc/self/cgroup."""
    out = {}
    try:
        text = open("/proc/self/cgroup").read()
    except OSError:
        return out
    for line in text.splitlines():
        parts = line.split(":", 2)
        if len(parts) != 3:
            continue
        hid, ctrls, path = parts
        if hid == "0" and ctrls == "":
            out["v2"] = path
        else:
            for c in ctrls.split(","):
                out["v1:" + c] = path
    return out


def mounts():
    """{"cgroup2": mountpoint, "v1:<controller>": mountpoint}."""
    out = {}
    try:
        text = open("/proc/self/mountinfo").read()
    except OSError:
        return out
    for line in text.splitlines():
        left, _, right = line.partition(" - ")
        f = left.split()
        r = right.split()
        if len(f) < 5 or len(r) < 3:
            continue
        mp, fstype, opts = f[4], r[0], r[2]
        if fstype == "cgroup2":
            out.setdefault("cgroup2", mp)
        elif fstype == "cgroup":
            for c in opts.split(","):
                out.setdefault("v1:" + c, mp)
    return out


def levels(mp, path):
    """The cgroup folder for `path` under mountpoint `mp`, then each parent up
    to the mountpoint."""
    rel = path.strip("/")
    d = os.path.join(mp, rel) if rel else mp
    if not os.path.isdir(d):
        d = mp  # a cgroup namespace: the process's cgroup is the mount's root
    out = [d]
    while os.path.abspath(d) != os.path.abspath(mp):
        d = os.path.dirname(d)
        out.append(d)
    return out


def read(path):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return None


def linux():
    try:
        cpus = len(os.sched_getaffinity(0))
    except (AttributeError, OSError):
        cpus = os.cpu_count() or 1
    total = None
    for line in (read("/proc/meminfo") or "").splitlines():
        if line.startswith("MemTotal:"):
            total = int(line.split()[1]) * 1024
    paths, mps = cgroup_paths(), mounts()
    quota, limit = None, None
    if "v2" in paths and "cgroup2" in mps:
        for d in levels(mps["cgroup2"], paths["v2"]):
            q = (read(os.path.join(d, "cpu.max")) or "").split()
            if len(q) == 2 and q[0] != "max" and int(q[1]) > 0:
                n = int(q[0]) // int(q[1])
                quota = n if quota is None else min(quota, n)
            m = read(os.path.join(d, "memory.max"))
            if m and m != "max":
                limit = int(m) if limit is None else min(limit, int(m))
    for key in ("v1:cpu", "v1:memory"):
        if key in paths and key in mps:
            for d in levels(mps[key], paths[key]):
                if key == "v1:cpu":
                    q, per = read(os.path.join(d, "cpu.cfs_quota_us")), read(os.path.join(d, "cpu.cfs_period_us"))
                    if q and per and int(q) > 0 and int(per) > 0:
                        n = int(q) // int(per)
                        quota = n if quota is None else min(quota, n)
                else:
                    m = read(os.path.join(d, "memory.limit_in_bytes"))
                    if m and m.isdigit():
                        limit = int(m) if limit is None else min(limit, int(m))
    if quota is not None:
        cpus = min(cpus, max(quota, 1))
    mem = total
    if limit is not None and (total is None or limit < total):
        mem = limit
    return cpus, mem


def other():
    cpus = os.cpu_count() or 1
    mem = None
    if sys.platform == "darwin":
        mem = int(subprocess.run(["sysctl", "-n", "hw.memsize"], capture_output=True, text=True,
                                 check=True).stdout.strip())
    else:
        try:
            mem = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES")
        except (ValueError, OSError):
            pass
    return cpus, mem


cpus, mem = linux() if sys.platform.startswith("linux") else other()
if not mem:
    sys.exit("machine.py: cannot tell this machine's memory")
print("cpus %d memory %d" % (cpus, mem))
