"""at-once.py OUT NAME WANT [--formula]

Judge a run of box.sh's jobs case: run NAME in OUT accepted (exit 0), each of
its eight checks logged one start and one end (OUT/NAME.stamps, written by
box-stamp.sh), and the most that ran at once is WANT. With --formula, WANT must
also be the default this container's own figures give (OUT/machine.json):
max(1, min(CPUs, floor(memory / 2 GiB))), where CPUs is what
available_parallelism says and memory is the lower of the cgroup's
memory.max and MemTotal. Prints what it found and a FAIL line per problem;
exits 1 if there is one.
"""
import json
import os
import sys

out, name, want = sys.argv[1], sys.argv[2], int(sys.argv[3])
formula = "--formula" in sys.argv[4:]
bad = []
r = json.load(open(os.path.join(out, name + ".json")))
ev = {}
try:
    for line in open(os.path.join(out, name + ".stamps")):
        c, e, t = line.split()
        ev.setdefault(c, {}).setdefault(e, []).append(float(t))
except OSError:
    pass
checks = ["j%d" % i for i in range(1, 9)]
most = None
if sorted(ev) != checks or not all(
        sorted(v) == ["end", "start"] and len(v["start"]) == 1 and len(v["end"]) == 1 for v in ev.values()):
    bad.append("the checks did not each log one start and one end: %s"
               % {c: {e: len(t) for e, t in v.items()} for c, v in ev.items()})
else:
    # At equal times an end sorts before a start.
    points = sorted([(v["start"][0], 1) for v in ev.values()] + [(v["end"][0], -1) for v in ev.values()])
    n = most = 0
    for _, d in points:
        n += d
        most = max(most, n)
head = ""
try:
    head = open(os.path.join(out, name + ".err"), encoding="utf-8", errors="replace").readline().strip()
except OSError:
    pass
print("%s: exit %s in %ss; most checks at once: %s, want %d (stderr starts: %r)"
      % (name, r["exit"], r["secs"], most, want, head[:200]))
if r["exit"] != 0:
    bad.append("exit %s, want 0 (accept)" % r["exit"])
if most is not None and most != want:
    bad.append("%s checks ran at once, want %d" % (most, want))
if formula:
    m = json.load(open(os.path.join(out, "machine.json")))
    mem = m["memtotal"]
    if m["memory.max"] not in (None, "max"):
        mem = min(mem, int(m["memory.max"]))
    f = max(1, min(m["cpus"], mem // (2 << 30)))
    print("%s: this container: %s CPUs, memory %d bytes (memory.max %s, MemTotal %d): the default is %d"
          % (name, m["cpus"], mem, m["memory.max"], m["memtotal"], f))
    if f != want:
        bad.append("this container's figures give a default of %d, not the %d expected for its size" % (f, want))
for b in bad:
    print("FAIL: %s: %s" % (name, b))
sys.exit(1 if bad else 0)
