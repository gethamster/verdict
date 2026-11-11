"""peak.py LOG: print the most checks that ran at once by LOG's stamps
(stamp.sh), or "bad: ..." when a check did not log one start and one end."""
import sys

ev = {}
try:
    for line in open(sys.argv[1]):
        c, e, t = line.split()
        ev.setdefault(c, {}).setdefault(e, []).append(float(t))
except OSError as e:
    print("bad: %s" % e)
    sys.exit(0)
if not ev or not all(sorted(v) == ["end", "start"] and len(v["start"]) == 1 and len(v["end"]) == 1
                     for v in ev.values()):
    print("bad: %s" % {c: {e: len(t) for e, t in v.items()} for c, v in ev.items()})
    sys.exit(0)
points = sorted([(v["start"][0], 1) for v in ev.values()] + [(v["end"][0], -1) for v in ev.values()],
                key=lambda p: (p[0], p[1]))
most = cur = 0
for _, d in points:
    cur += d
    most = max(most, cur)
print(most)
