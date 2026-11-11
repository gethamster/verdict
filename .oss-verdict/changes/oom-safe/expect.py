"""expect.py OUTDIR NAME [EXPECTATION...]

Judge run NAME of a container scenario from what box.sh wrote in OUTDIR
(NAME.json, NAME.err; see box.sh and rec.py). Prints what the run did, then
a FAIL line for each expectation it misses. Exits 0 when all hold, 1 when one
does not, and 127 when the scenario itself did not happen as it must for the
run to be judged (an OOM kill that had to happen did not, or one that must
not happen did): then nothing else is judged.

Scenario conditions (127 when missed):
  --kills-min K      the cgroup's oom_kill counter rose by at least K during
                     the run (between just before the CLI started and just
                     after it ended).
  --no-kills         it did not rise during the run.
  --kills-before-min K
                     it was at least K before the run (a kill came earlier).
  --max-min K        the cgroup's memory.events `max` counter (the times
                     its usage hit memory.max) rose by at least K during
                     the run.
  --vmstat-min K     /proc/vmstat's oom_kill, which counts the whole VM, rose
                     by at least K during the run.
Expectations (FAIL when missed):
  --exit N           the CLI exited N.
  --marks M=N,...    OUTDIR/NAME.marks, to which a check of the run appends
                     "ID start" before its sleep and "ID end" after it,
                     holds mark M (ID.start or ID.end) exactly N times.
  --nothing          nothing was recorded: the store holds no attempt,
                     evidence, verdict, verdict obligation or check run, and
                     `show` found no verdict (exit 2).
  --recorded DEC     the store holds one attempt and one verdict, DEC.
  --results OB=R,... the evidence is exactly one result R for each obligation
                     OB listed, and none for any other.
  --oom-line         the last stderr line that says the machine ran out of
                     memory gives the count: it holds `memory` or `OOM` (any
                     case) and a whole number, and the whole
                     number nearest a word starting with `kill` or `process`
                     (any case) is the number of OOM kills during the run,
                     or, with --line-kills K, K. The rest of the wording is
                     free.
  --line-kills K     the number the out-of-memory line must give: the kills
                     of the run's last attempt, when it ran the checks again
                     one at a time after a kill with checks at once.
  --no-oom-line      no stderr line says `out of memory` or `OOM` (any case).
  --kills-max K      the cgroup's oom_kill counter rose by at most K during
                     the run (FAIL, not 127: the run made more attempts).
  --kills-atleast K  the counter rose by at least K (FAIL, not 127: the run
                     made fewer attempts).
  --jobs J           every piece of evidence has `jobs` J in its observation.
  --says REGEX       some stderr line matches REGEX (Python, any case).
  --not-says REGEX   no stderr line matches REGEX (Python, any case).
"""
import argparse
import json
import os
import re
import sys

ap = argparse.ArgumentParser()
ap.add_argument("outdir")
ap.add_argument("name")
ap.add_argument("--kills-min", type=int)
ap.add_argument("--no-kills", action="store_true")
ap.add_argument("--kills-before-min", type=int)
ap.add_argument("--vmstat-min", type=int)
ap.add_argument("--max-min", type=int)
ap.add_argument("--exit", type=int)
ap.add_argument("--marks")
ap.add_argument("--nothing", action="store_true")
ap.add_argument("--recorded")
ap.add_argument("--results")
ap.add_argument("--oom-line", action="store_true")
ap.add_argument("--line-kills", type=int)
ap.add_argument("--no-oom-line", action="store_true")
ap.add_argument("--kills-max", type=int)
ap.add_argument("--kills-atleast", type=int)
ap.add_argument("--jobs", type=int)
ap.add_argument("--says", action="append", default=[])
ap.add_argument("--not-says", action="append", default=[])
a = ap.parse_args()

path = os.path.join(a.outdir, a.name + ".json")
try:
    with open(path) as f:
        r = json.load(f)
except (OSError, ValueError) as e:
    print("could not run: %s: no record of the run (%s)" % (a.name, e))
    sys.exit(127)
try:
    with open(os.path.join(a.outdir, a.name + ".err"), encoding="utf-8", errors="replace") as f:
        err = f.read()
except OSError:
    err = ""
kills = r["kills_after"] - r["kills_before"]
print(
    "%s: exit %s in %ss; OOM kills in its cgroup during the run: %d (%d before it); "
    "memory.events max +%d; /proc/vmstat oom_kill +%d; store %s; verdicts %s; evidence %s; show exit %s"
    % (a.name, r["exit"], r["secs"], kills, r["kills_before"], r["max_after"] - r["max_before"],
       r["vmstat_after"] - r["vmstat_before"], r.get("rows"), r.get("decisions"), r.get("evidence"), r["show"])
)

if a.kills_min is not None and kills < a.kills_min:
    print("could not run: %s: the scenario needs at least %d OOM kill(s) during the run and there were %d"
          % (a.name, a.kills_min, kills))
    sys.exit(127)
if a.no_kills and kills != 0:
    print("could not run: %s: the scenario needs no OOM kill during the run and there were %d" % (a.name, kills))
    sys.exit(127)
if a.kills_before_min is not None and r["kills_before"] < a.kills_before_min:
    print("could not run: %s: the scenario needs an OOM kill before the run and there was none" % a.name)
    sys.exit(127)

vm = r["vmstat_after"] - r["vmstat_before"]
hit = r["max_after"] - r["max_before"]
if a.max_min is not None and hit < a.max_min:
    print("could not run: %s: the scenario needs the cgroup to hit its memory limit during the run "
          "(memory.events max +%d) and it rose by %d" % (a.name, a.max_min, hit))
    sys.exit(127)
if a.vmstat_min is not None and vm < a.vmstat_min:
    print("could not run: %s: the scenario needs /proc/vmstat's oom_kill to rise by at least %d during the run "
          "and it rose by %d" % (a.name, a.vmstat_min, vm))
    sys.exit(127)

bad = []
if a.exit is not None and r["exit"] != a.exit:
    bad.append("exit %s, want %d" % (r["exit"], a.exit))
if a.marks:
    try:
        got = [".".join(l.split()) for l in open(os.path.join(a.outdir, a.name + ".marks"))]
    except OSError:
        got = []
    for spec in a.marks.split(","):
        mark, _, n = spec.partition("=")
        if got.count(mark) != int(n):
            bad.append("the marks hold %s %d times, want %s (marks: %s)" % (mark, got.count(mark), n, ",".join(got) or "none"))
if a.nothing:
    rows = r.get("rows") or {}
    held = {t: n for t, n in rows.items() if n}
    if held:
        bad.append("the store holds %s, want no attempt, evidence, verdict or check run" % held)
    if r["show"] != 2:
        bad.append("show exited %s, want 2 (no verdict)" % r["show"])
if a.recorded:
    rows = r.get("rows") or {}
    if rows.get("attempts") != 1 or r.get("decisions") != [a.recorded]:
        bad.append("the store holds %s attempt(s) and verdicts %s, want one attempt and one verdict, %s"
                   % (rows.get("attempts"), r.get("decisions"), a.recorded))
if a.results:
    want = {}
    for item in a.results.split(","):
        ob, res = item.split("=")
        want[ob] = [res]
    if r.get("evidence") != want:
        bad.append("the evidence is %s, want %s" % (r.get("evidence"), want))
if a.oom_line:
    said = []
    ok = False
    told = kills if a.line_kills is None else a.line_kills
    for line in err.splitlines():
        if not re.search(r"memory|\boom\b", line, re.I):
            continue
        nums = [(int(m.group()), m.start(), m.end()) for m in re.finditer(r"(?<![\w.])\d+(?![\w.])", line)]
        words = [(m.start(), m.end()) for m in re.finditer(r"(?i)\b(kill|process)\w*", line)]
        if not nums or not words:
            said.append("%r gives no number of processes killed" % line[:300])
            continue

        def gap(n, w):
            if w[0] >= n[2]:
                return w[0] - n[2]
            if n[1] >= w[1]:
                return n[1] - w[1]
            return 0

        count = min(nums, key=lambda n: min(gap(n, w) for w in words))[0]
        # The last such line decides: it is the run's error, after any
        # line about an earlier attempt.
        ok = count == told
        if ok:
            last = line
        else:
            said.append("%r says %d killed, want %d" % (line[:300], count, told))
    if ok:
        print("%s: the out-of-memory line: %r" % (a.name, last[:300]))
    else:
        bad.append("no stderr line says the machine ran out of memory and how many processes were killed (%d)%s; "
                   "stderr starts: %r" % (told, (": " + "; ".join(said)) if said else "", err[:600]))
if a.no_oom_line:
    for line in err.splitlines():
        if re.search(r"out of memory|\boom\b", line, re.I):
            bad.append("stderr says the machine ran out of memory, and it did not: %r" % line[:300])
if a.kills_atleast is not None and kills < a.kills_atleast:
    bad.append("%d OOM kills during the run, want at least %d (one per attempt)" % (kills, a.kills_atleast))
if a.kills_max is not None and kills > a.kills_max:
    bad.append("%d OOM kills during the run, want at most %d" % (kills, a.kills_max))
if a.jobs is not None and (not r.get("jobs") or any(j != a.jobs for j in r["jobs"])):
    bad.append("the evidence's jobs are %s, want all %d" % (r.get("jobs"), a.jobs))
for rx in a.says:
    hits = [l for l in err.splitlines() if re.search(rx, l, re.I)]
    if hits:
        print("%s: stderr line matching %r: %r" % (a.name, rx, hits[0][:300]))
    else:
        bad.append("no stderr line matches %r; stderr starts: %r" % (rx, err[:600]))
for rx in a.not_says:
    hits = [l for l in err.splitlines() if re.search(rx, l, re.I)]
    if hits:
        bad.append("a stderr line matches %r: %r" % (rx, hits[0][:300]))
for b in bad:
    print("FAIL: %s: %s" % (a.name, b))
sys.exit(1 if bad else 0)
