"""rec.py: what box.sh saw in a container, as JSON. Run by box.sh only.

rec.py machine OUT CGDIR CPUS
    The container: its cgroup folder and that folder's cpu.max, memory.max
    and memory.swap.max, MemTotal (bytes), what available_parallelism said
    (CPUS), the user, and /proc/self/cgroup.
rec.py run OUT KIND DB KEY=VALUE...
    One run: its exit code (rc), wall time (t0, t1), the cgroup's oom_kill
    (kill0, kill1) and max (max0, max1) counters and /proc/vmstat's oom_kill
    (vm0, vm1) before and after it, and show's exit code (show, or none). For
    a sqlite KIND, also what the store DB holds: the rows of each table that
    a run records into, the verdicts' decisions, and each obligation's
    evidence results, and each piece of evidence's `jobs`.
"""
import json
import os
import sqlite3
import sys


def read(path):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return None


mode = sys.argv[1]
if mode == "machine":
    out, cg, cpus = sys.argv[2:5]
    memtotal = [int(l.split()[1]) * 1024 for l in open("/proc/meminfo") if l.startswith("MemTotal:")][0]
    r = {
        "cgroup_dir": cg,
        "cpu.max": read(cg + "/cpu.max"),
        "memory.max": read(cg + "/memory.max"),
        "memory.swap.max": read(cg + "/memory.swap.max"),
        "memtotal": memtotal,
        "cpus": int(cpus) if cpus.isdigit() else None,
        "uid": os.getuid(),
        "proc_self_cgroup": read("/proc/self/cgroup"),
    }
else:
    out, kind, db = sys.argv[2:5]
    kv = dict(a.split("=", 1) for a in sys.argv[5:])
    r = {
        "exit": int(kv["rc"]),
        "secs": round(float(kv["t1"]) - float(kv["t0"]), 2),
        "kills_before": int(kv["kill0"]),
        "kills_after": int(kv["kill1"]),
        "max_before": int(kv["max0"]),
        "max_after": int(kv["max1"]),
        "vmstat_before": int(kv["vm0"]),
        "vmstat_after": int(kv["vm1"]),
        "show": None if kv["show"] == "none" else int(kv["show"]),
    }
    if kind == "sqlite":
        c = sqlite3.connect(db)
        count = lambda t: c.execute("select count(*) from " + t).fetchone()[0]
        r["rows"] = {t: count(t) for t in ("attempts", "evidence", "verdicts", "verdict_obligations", "check_runs")}
        r["decisions"] = [d for (d,) in c.execute("select decision from verdicts order by id")]
        ev = {}
        jobs = []
        for ob, obs in c.execute("select obligation_id, observation from evidence order by id"):
            o = json.loads(obs)
            ev.setdefault(ob, []).append(o.get("result"))
            jobs.append(o.get("jobs"))
        r["evidence"] = ev
        r["jobs"] = jobs
with open(out, "w") as f:
    json.dump(r, f, indent=1)
