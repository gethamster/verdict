"""attribution.py ERR OUT: check what a run of output-attributed.sh's
contract showed, given its stderr (ERR) and stdout (OUT).

Checks `alpha` and `bravo` print, through talk.sh, payload lines starting
`AAA-` and `BBB-`. Each payload line must be on exactly one line of ERR,
in full; that line must contain its check's id, and must hold nothing of
the other check's output nor a second line of its own. Each check's lines
from one stream keep their order. OUT carries no payload. Exit 1 on any
problem, printing the first few.
"""
import sys

CHECKS = {"alpha": "AAA", "bravo": "BBB"}


def payloads(p):
    out = [f"{p}-{i:03d}-left~right" for i in range(1, 21)]
    out += [f"{p}-long-{'0' * 1000}-end", f"{p}-done", f"{p}-last-no-newline"]
    err = [f"{p}-{i:03d}-err" for i in range(1, 21)]
    return {"stdout": out, "stderr": err}


def short(s):
    return repr(s if len(s) <= 90 else s[:60] + "..." + s[-25:])


with open(sys.argv[1], encoding="utf-8", errors="replace") as f:
    lines = f.read().split("\n")
with open(sys.argv[2], encoding="utf-8", errors="replace") as f:
    out = f.read()
problems = []
shown = 0
for cid, p in CHECKS.items():
    other = next(c for c in CHECKS if c != cid)
    for stream, want in payloads(p).items():
        last = -1
        for w in want:
            at = [k for k, line in enumerate(lines) if w in line]
            if len(at) != 1:
                problems.append(f"{cid}'s {stream} line {short(w)} is on {len(at)} lines, want 1")
                continue
            line = lines[at[0]]
            if cid not in line:
                problems.append(f"{cid}'s {stream} line is not tagged with `{cid}`: {short(line)}")
            elif other in line or CHECKS[other] + "-" in line:
                problems.append(f"{cid}'s {stream} line shares a line with {other}'s output: {short(line)}")
            elif line.count(p + "-") != 1:
                problems.append(f"{cid}'s {stream} line shares a line with another of its lines: {short(line)}")
            else:
                shown += 1
            if at[0] < last:
                problems.append(f"{cid}'s {stream} line {short(w)} is shown before the line printed ahead of it")
            last = at[0]
for p in CHECKS.values():
    if p + "-" in out:
        problems.append(f"check output ({p}-...) is on stdout, which carries the verdict")
total = sum(len(v) for p in CHECKS.values() for v in payloads(p).values())
print(f"{shown} of {total} check lines shown whole, alone and tagged with their check's id")
for x in problems[:8]:
    print("FAIL:", x)
if len(problems) > 8:
    print(f"FAIL: ... and {len(problems) - 8} more")
sys.exit(1 if problems else 0)
