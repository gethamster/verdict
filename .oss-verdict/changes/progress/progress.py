"""progress.py LOG --checks SPEC [checks...]: check the progress that
`oss-verdict run` showed on stderr, from what stamp.py logged (LOG): each
stderr line with the time it arrived, and the times the scenario's checks
touched their markers (`<id>.start` first, `<id>.end` last).

SPEC lists the scenario's checks: ID=RESULT:SECS,... where RESULT is pass or
fail and SECS how long the check sleeps. Prints what it read, then one
"FAIL: ..." line per problem, and exits 1 if there is any.

The wording is free. Only these are read from a line:
- A check is named on a line when its id appears as a whole word: not next
  to a letter, digit, `_` or `-`.
- A duration is a number with a time unit (ms, s, sec, secs, seconds, m,
  min, mins, minutes, h, hr, hrs, hours; any case), several in a row adding
  up (`1m 05s`, `1h2m3s`), or a clock time M:SS, MM:SS or H:MM:SS; decimals
  are allowed.
- A memory size is a number with a unit: B, bytes, K, KB, KiB, M, MB, MiB,
  G, GB, GiB, T, TB, TiB (any case). It is right when, read in powers of
  1024 or of 1000, it is within 5% of the true size or within one unit of
  its last printed digit (`8 GB` for 7.6 GiB).
- A count is a whole number that is not part of a duration, a memory size
  or a word. The count beside a word is the one nearest to it on the line,
  counting the characters between them.
- A result: `pass` or `passed` for a pass, `fail` or `failed` for a fail
  (any case; `fail-fast` and `fail fast` are not results).
- An elapsed time is right on a line that arrived T s after the CLI started
  when a duration on it is between T - H - 1.5 and T + 0.5 s, where H is
  when the header arrived (0 without one): the run's clock may start with
  the process or with the header, and the time may be rounded either way.

Checks (each optional):
  --header N:J:C:M    the header: the first stderr line that mentions "CPU"
                      (any case). It arrives before any line naming a
                      check and by 0.2 s after the first check's start
                      marker (the marker comes a little after the CLI
                      starts the check), and on it: the count
                      beside the first "check" is N, the count beside the
                      first "CPU" is C, another count is J (how many run at
                      once; "-" skips this), and a memory size is M bytes.
  --events            every check has a start line and an end line, and
                      every progress line is right (below).
  --heartbeat ID:W    while check ID runs (from 1 s after its start to 0.5 s
                      before its end), at least one progress line names it,
                      every progress line then is right with W checks
                      waiting, and from ID's start to its end no 31 s pass
                      without a progress line.
  --summary           the summary (below) is right, with the "more CPUs"
                      hint exactly when some check waited.
  --payload ID=P,...  checks ID print payload lines starting `P-` through
                      talk.sh: each one is shown once, whole, alone on its
                      line and tagged with ID, in order; a line holding a
                      payload holds nothing else but a prefix naming ID and
                      no other check and no waiting count; stderr has no
                      carriage return or escape sequence and ends with a
                      newline. Payload lines are not progress lines.

A start line for check X names X and arrives from 0.5 s before X's start
marker to 1.5 s after it. An end line for X names X, says X's result, has a
duration between SECS - 0.6 and SECS + 1.5 (X's own time), and arrives from
0.2 s before X's end marker to 1.5 s after it.

A progress line is a line naming a check, other than the header, up to the
last line that reports a check's end (names it with its result) within 1.5 s
of its end marker. It is right when:
- it gives the elapsed time (above);
- it names every check running then (started and not ended), and names no
  other check, leaving out only checks whose start or end marker is within
  1.5 s before or 0.5 s after the line arrived (so an end line may name the
  check that just ended);
- the count beside "waiting", "queued", "queue" or "pending" (any case) is
  how many checks had not started then, within the same allowance.

The summary is the first line after that last end line that has a word
starting with "wait" (any case) and a duration. One of its durations is the
elapsed time (the run's wall time); another is the total time checks waited
for a free slot: the sum, over the checks, of how long after the first start
marker each one's start marker came, within 1 s plus 0.2 s per check that
waited. When nothing waited (no start marker came more than 0.5 s after the
first), that other duration is at most 0.5 s. The summary mentions "CPU"
(any case) when some check waited; when nothing waited, no line after the
last end line mentions it.
"""
import argparse
import json
import re
import sys

ap = argparse.ArgumentParser()
ap.add_argument("log")
ap.add_argument("--name", default="run")
ap.add_argument("--checks", required=True)
ap.add_argument("--header")
ap.add_argument("--events", action="store_true")
ap.add_argument("--heartbeat")
ap.add_argument("--summary", action="store_true")
ap.add_argument("--payload")
a = ap.parse_args()
name = a.name
problems = []


def fail(msg):
    problems.append(f"{name}: {msg}")


with open(a.log) as f:
    log = json.load(f)
LINES = [(t, s) for t, s in log["lines"]]
EV = log["events"]
SPEC = {}
for item in a.checks.split(","):
    cid, _, rest = item.partition("=")
    res, _, secs = rest.partition(":")
    SPEC[cid] = (res, float(secs))
IDS = list(SPEC)
START = {c: EV.get(c + ".start") for c in IDS}
END = {c: EV.get(c + ".end") for c in IDS}
PAYLOAD = {}
if a.payload:
    for item in a.payload.split(","):
        cid, _, p = item.partition("=")
        PAYLOAD[cid] = p

# ---- reading a line -------------------------------------------------------

UNIT = r"(ms|milliseconds?|s|secs?|seconds?|m|mins?|minutes?|h|hrs?|hours?)"
COMP = re.compile(r"(?<![\w.])(\d+(?:\.\d+)?)\s?" + UNIT + r"(?![A-Za-z])", re.I)
CLOCK = re.compile(r"(?<![\w.:])(\d+):([0-5]\d)(?::([0-5]\d))?(\.\d+)?(?![\w:])")
MEM = re.compile(r"(?<![\w.])(\d+(?:\.\d+)?)\s?(bytes|[KMGT]i?B|[KMGT]|B)(?![A-Za-z])", re.I)
COUNT = re.compile(r"(?<![\w.:])\d+(?![\w:]|\.\d)")
RANK = {"h": 3, "m": 2, "s": 1, "ms": 0}
SCALE = {"h": 3600, "m": 60, "s": 1, "ms": 0.001}


def unit_of(u):
    u = u.lower()
    if u.startswith("ms") or u.startswith("milli"):
        return "ms"
    return u[0]


def durations(s):
    """[(seconds, start, end)] for the durations on s."""
    out = []
    comps = list(COMP.finditer(s))
    i = 0
    while i < len(comps):
        m = comps[i]
        u = unit_of(m.group(2))
        total, beg, end = float(m.group(1)) * SCALE[u], m.start(), m.end()
        j = i + 1
        while j < len(comps):
            n = comps[j]
            nu = unit_of(n.group(2))
            if n.start() - end <= 1 and s[end:n.start()].strip() == "" and RANK[nu] < RANK[u]:
                total += float(n.group(1)) * SCALE[nu]
                end, u = n.end(), nu
                j += 1
            else:
                break
        out.append((total, beg, end))
        i = j
    for m in CLOCK.finditer(s):
        if any(b <= m.start() < e for _, b, e in out):
            continue
        a1, a2, a3, frac = m.group(1), m.group(2), m.group(3), m.group(4) or ""
        if a3 is None:
            v = int(a1) * 60 + int(a2)
        else:
            v = int(a1) * 3600 + int(a2) * 60 + int(a3)
        out.append((v + (float(frac) if frac else 0.0), m.start(), m.end()))
    return out


def memories(s):
    """[(value, unit, printed decimals, start, end)]."""
    out = []
    for m in MEM.finditer(s):
        v = m.group(1)
        dec = len(v.split(".")[1]) if "." in v else 0
        out.append((float(v), m.group(2), dec, m.start(), m.end()))
    return out


def counts(s, taken):
    out = []
    for m in COUNT.finditer(s):
        if any(b < m.end() and m.start() < e for b, e in taken):
            continue
        out.append((int(m.group(0)), m.start(), m.end()))
    return out


def nearest(s, word, nums):
    """The count nearest each match of `word`: [(value, start, end) or None]."""
    out = []
    for k in re.finditer(word, s, re.I):
        best = None
        for n in nums:
            d = n[1] - k.end() if n[1] >= k.end() else k.start() - n[2]
            if best is None or d < best[0]:
                best = (d, n)
        out.append(best[1] if best else None)
    return out


def word(cid):
    return re.compile(r"(?<![A-Za-z0-9_-])" + re.escape(cid) + r"(?![A-Za-z0-9_-])")


WORDS = {c: word(c) for c in IDS}
RESULT = {
    "pass": re.compile(r"(?<![A-Za-z])pass(ed)?(?![A-Za-z])", re.I),
    "fail": re.compile(r"(?<![A-Za-z])fail(ed)?(?![A-Za-z])(?![-_ ]fast)", re.I),
}
WAITING = r"(?<![A-Za-z])(waiting|queued|queue|pending)(?![A-Za-z])"


def named(s):
    return {c for c in IDS if WORDS[c].search(s)}


def short(s):
    return repr(s if len(s) <= 160 else s[:120] + "..." + s[-30:])


def mem_ok(v, unit, dec, true):
    u = unit.lower()
    if u in ("b", "bytes"):
        bases = [1]
    else:
        k = "kmgt".index(u[0]) + 1
        bases = [1024 ** k] if "i" in u else [1024 ** k, 1000 ** k]
    for base in bases:
        t = true / base
        if abs(v - t) <= max(0.05 * t, 10 ** -dec):
            return True
    return False


def is_payload(s):
    return any(p + "-" in s for p in PAYLOAD.values())


# ---- the timeline ---------------------------------------------------------

for c in IDS:
    if START[c] is None:
        fail(f"check {c} never started (no {c}.start marker)")
    elif END[c] is None:
        fail(f"check {c} never ended (no {c}.end marker)")
STARTS = [v for v in START.values() if v is not None]
ENDS = [v for v in END.values() if v is not None]
LAST_END = max(ENDS) if ENDS else None


def running(t):
    return {c for c in IDS if START[c] is not None and START[c] <= t and (END[c] is None or END[c] > t)}


def moving(t):
    out = set()
    for c in IDS:
        for x in (START[c], END[c]):
            if x is not None and t - 1.5 <= x <= t + 0.5:
                out.add(c)
    return out


def waiting(t):
    return sum(1 for c in IDS if START[c] is None or START[c] > t)


HEADER = next((i for i, (_, s) in enumerate(LINES) if re.search("cpu", s, re.I)), None)
# The run's clock may start with the process or with the header.
T_HEADER = LINES[HEADER][0] if HEADER is not None else 0.0


def elapsed_ok(t, s):
    return any(t - T_HEADER - 1.5 <= d <= t + 0.5 for d, _, _ in durations(s))


def end_lines(c):
    """[(index, t, s)]: the lines that could report check c's end: they name
    c and arrive from 0.2 s before its end marker to 1.5 s after it."""
    en = END[c]
    if en is None:
        return []
    return [(i, t, s) for i, (t, s) in enumerate(LINES)
            if en - 0.2 <= t <= en + 1.5 and WORDS[c].search(s) and not is_payload(s)]


def last_end_index():
    """The index of the last line that reports a check's end (names it with its
    result), else of the last line that arrived by 1.5 s after the last end
    marker."""
    found = [i for c in IDS for i, t, s in end_lines(c) if RESULT[SPEC[c][0]].search(s)]
    if found:
        return max(found)
    if LAST_END is None:
        return -1
    return max((i for i, (t, _) in enumerate(LINES) if t <= LAST_END + 1.5), default=-1)


def progress_lines():
    last = last_end_index()
    return [(i, t, s) for i, (t, s) in enumerate(LINES)
            if i != HEADER and i <= last and named(s) and not is_payload(s)]


def line_right(t, s, why):
    """Check one progress line; return its problems."""
    out = []
    if not elapsed_ok(t, s):
        out.append(f"{why} at {t:.2f}s gives no elapsed time near {t:.1f}s "
                   f"(durations read: {[round(d, 2) for d, _, _ in durations(s)]}): {short(s)}")
    run, mov, got = running(t), moving(t), named(s)
    missing = sorted(run - mov - got)
    extra = sorted(got - run - mov)
    if missing:
        out.append(f"{why} at {t:.2f}s does not name {missing}, which were running: {short(s)}")
    if extra:
        out.append(f"{why} at {t:.2f}s names {extra}, which were not running: {short(s)}")
    lo, hi = waiting(t + 0.5), waiting(t - 1.5)
    taken = [(b, e) for _, b, e in durations(s)] + [(m[3], m[4]) for m in memories(s)]
    near = [n for n in nearest(s, WAITING, counts(s, taken)) if n]
    if not near:
        out.append(f"{why} at {t:.2f}s gives no waiting count (a count beside \"waiting\"): {short(s)}")
    elif not any(lo <= n[0] <= hi for n in near):
        want = str(lo) if lo == hi else f"{lo} to {hi}"
        out.append(f"{why} at {t:.2f}s says {[n[0] for n in near]} waiting, want {want}: {short(s)}")
    return out


# ---- checks ---------------------------------------------------------------

print(f"{name}: exit {log['exit']} in {log['secs']}s; {len(LINES)} stderr lines; markers: "
      + ", ".join(f"{c} {START[c]}-{END[c]}" for c in IDS))

if a.header:
    n_want, j_want, c_want, m_want = a.header.split(":")
    if HEADER is None:
        fail("no header: no stderr line mentions CPUs")
    else:
        t, s = LINES[HEADER]
        print(f"{name}: header at {t:.2f}s: {short(s)}")
        before = [i for i, (_, x) in enumerate(LINES) if i < HEADER and named(x) and not is_payload(x)]
        if before:
            fail(f"a line naming a check comes before the header: {short(LINES[before[0]][1])}")
        if STARTS and t > min(STARTS) + 0.2:
            fail(f"the header arrived at {t:.2f}s, after the first check started ({min(STARTS):.2f}s)")
        mems = memories(s)
        taken = [(m[3], m[4]) for m in mems] + [(b, e) for _, b, e in durations(s)]
        nums = counts(s, taken)
        nc = nearest(s, r"check", nums)
        cc = nearest(s, r"cpu", nums)
        n_tok = nc[0] if nc else None
        c_tok = cc[0] if cc else None
        if n_tok is None or n_tok[0] != int(n_want):
            fail(f"the header's check count is {n_tok[0] if n_tok else 'missing'}, want {n_want}: {short(s)}")
        if c_tok is None or c_tok[0] != int(c_want):
            fail(f"the header's CPU count is {c_tok[0] if c_tok else 'missing'}, want {c_want}: {short(s)}")
        if j_want != "-":
            rest = [x[0] for x in nums if x is not n_tok and x is not c_tok]
            if int(j_want) not in rest:
                fail(f"the header does not say {j_want} run at once (other counts on it: {rest}): {short(s)}")
        if not any(mem_ok(v, u, d, int(m_want)) for v, u, d, _, _ in mems):
            fail(f"the header's memory is {[f'{v:g} {u}' for v, u, *_ in mems] or 'missing'}, want "
                 f"{int(m_want) / 1024 ** 3:.2f} GiB ({int(m_want)} bytes): {short(s)}")

if a.events:
    for c in IDS:
        res, secs = SPEC[c]
        if START[c] is not None:
            st = START[c]
            if not any(st - 0.5 <= t <= st + 1.5 and WORDS[c].search(s) and not is_payload(s)
                       for t, s in LINES):
                fail(f"no line names {c} when it started ({st:.2f}s)")
        if END[c] is not None:
            en = END[c]
            near = [(t, s) for _, t, s in end_lines(c)]
            good = [(t, s) for t, s in near if RESULT[res].search(s)
                    and any(secs - 0.6 <= d <= secs + 1.5 for d, _, _ in durations(s))]
            if not good:
                fail(f"no line says {c} ended with {res} and its time (~{secs:g}s) when it ended "
                     f"({en:.2f}s); lines naming it then: {[short(s) for _, s in near][:3]}")
    pl = progress_lines()
    print(f"{name}: {len(pl)} progress lines")
    bad = []
    for i, t, s in pl:
        bad += line_right(t, s, "progress line")
    for b in bad[:10]:
        fail(b)
    if len(bad) > 10:
        fail(f"... and {len(bad) - 10} more wrong progress lines")

if a.heartbeat:
    hid, _, w = a.heartbeat.partition(":")
    st, en = START.get(hid), END.get(hid)
    if st is not None and en is not None:
        beats = [(t, s) for t, s in LINES if st + 1.0 <= t <= en - 0.5 and named(s) and not is_payload(s)]
        print(f"{name}: lines while {hid} ran ({st:.2f}s to {en:.2f}s): "
              + "; ".join(f"{t:.2f}s {short(s)}" for t, s in beats[:5]))
        if not beats:
            fail(f"no progress line while {hid} ran for {en - st:.1f}s (from {st + 1:.2f}s to {en - 0.5:.2f}s)")
        for t, s in beats:
            if waiting(t) != int(w):
                fail(f"setup: {waiting(t)} checks were waiting while {hid} ran, want {w}")
            for b in line_right(t, s, "heartbeat"):
                fail(b)
        times = [st] + [t for t, s in LINES if st - 0.5 <= t <= en + 1.5 and named(s)
                        and not is_payload(s)] + [en]
        times.sort()
        gap = max((y - x for x, y in zip(times, times[1:])), default=0)
        print(f"{name}: longest time without a progress line while {hid} ran: {gap:.2f}s")
        if gap > 31.0:
            fail(f"{gap:.1f}s passed without a progress line while {hid} ran, want at most 30 s")

if a.summary and LAST_END is not None:
    last = last_end_index()
    after = [(t, s) for t, s in LINES[last + 1:]]
    summ = next(((t, s) for t, s in after if re.search(r"(?<![A-Za-z])wait", s, re.I) and durations(s)), None)
    t0 = min(STARTS)
    waits = [max(0.0, START[c] - t0) for c in IDS if START[c] is not None]
    total = sum(waits)
    n_waited = sum(1 for x in waits if x > 0.5)
    waited = n_waited > 0
    print(f"{name}: checks waited {total:.2f}s in all ({n_waited} waited); summary: "
          + (f"{summ[0]:.2f}s {short(summ[1])}" if summ else "none"))
    if summ is None:
        fail("no summary after the last check ended: no line with a word starting with \"wait\" and a "
             f"duration (lines after it: {[short(s) for _, s in after][:4]})")
    else:
        t, s = summ
        ds = [d for d, _, _ in durations(s)]
        walls = [i for i, d in enumerate(ds) if t - T_HEADER - 1.5 <= d <= t + 0.5]
        if not walls:
            fail(f"the summary gives no wall time near {t:.1f}s (durations read: {ds}): {short(s)}")
        tol = 1.0 + 0.2 * n_waited
        if waited:
            fits = [i for i, d in enumerate(ds) if abs(d - total) <= tol]
        else:
            fits = [i for i, d in enumerate(ds) if d <= 0.5]
        if not any(i != j for i in walls for j in fits):
            want = f"{total:.1f}s (within {tol:.1f}s)" if waited else "0 (at most 0.5 s)"
            fail(f"the summary gives no total waiting time of {want} besides its wall time "
                 f"(durations read: {ds}): {short(s)}")
        if waited and not re.search("cpu", s, re.I):
            fail(f"checks waited {total:.1f}s, but the summary does not mention CPUs: {short(s)}")
    if not waited:
        cpu = [s for _, s in after if re.search("cpu", s, re.I)]
        if cpu:
            fail(f"nothing waited, but a line after the checks ended mentions CPUs: {short(cpu[0])}")

if a.payload:
    raw = "\n".join(s for _, s in LINES) + ("\n" + log["tail"] if log["tail"] else "")
    if "\r" in raw or "\x1b" in raw:
        fail("stderr holds a carriage return or an escape sequence: lines are redrawn, not whole")
    if log["tail"]:
        fail(f"stderr does not end with a newline: {short(log['tail'])}")
    texts = [s for _, s in LINES]
    shown = 0
    total = 0
    for cid, p in PAYLOAD.items():
        others = [c for c in IDS if c != cid]
        want = {"stdout": [f"{p}-{i:03d}-left~right" for i in range(1, 21)]
                + [f"{p}-long-{'0' * 1000}-end", f"{p}-done", f"{p}-last-no-newline"],
                "stderr": [f"{p}-{i:03d}-err" for i in range(1, 21)]}
        for stream, ws in want.items():
            prev = -1
            for w in ws:
                total += 1
                at = [k for k, x in enumerate(texts) if w in x]
                if len(at) != 1:
                    fail(f"{cid}'s {stream} line {short(w)} is on {len(at)} lines, want 1")
                    continue
                x = texts[at[0]]
                pre, _, post = x.partition(w)
                if not x.endswith(w):
                    fail(f"{cid}'s {stream} line has something after it: {short(x)}")
                elif not WORDS[cid].search(pre):
                    fail(f"{cid}'s {stream} line is not tagged with {cid}: {short(x)}")
                elif len(pre) > 80 or any(WORDS[o].search(pre) for o in others) \
                        or re.search(WAITING, pre, re.I) or is_payload(pre):
                    fail(f"{cid}'s {stream} line shares its line with something else: {short(x)}")
                else:
                    shown += 1
                if at[0] < prev:
                    fail(f"{cid}'s {stream} line {short(w)} is shown before the line printed ahead of it")
                prev = at[0]
    print(f"{name}: {shown} of {total} check output lines shown whole, alone and tagged")

for p in problems[:25]:
    print("FAIL:", p)
if len(problems) > 25:
    print(f"FAIL: {name}: ... and {len(problems) - 25} more")
sys.exit(1 if problems else 0)
