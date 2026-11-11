"""compare-records.py DEFAULT JOBS1: compare two in-toto statements that
`oss-verdict run --format in-toto` printed for the same files and contract
(same-record.sh), one from a default run and one from a --jobs 1 run, under
a contract that says `parallel = true`.

Prints one line per problem and exits 1 if there is any:
- in each, the evidence is listed by id, and its ids follow the contract's
  obligation order; the verdict lists the obligations in that order, and
  each one's evidence ids name evidence for that obligation;
- in each, the states and observations are the expected ones;
- how many checks the run allowed at once is on each record as it must be:
  every observation's `jobs` is above 1 in the default run and 1 in the
  --jobs 1 run, and the default run's verdict has exactly one limitation
  saying so (`at a time` or `at once`), the --jobs 1 run's none;
- after dropping ids, timestamps, durations, the attempt id, the runner id
  (which names the attempt), `jobs` and that limitation, and replacing
  evidence ids with the obligation and check they name, the two statements
  are equal.
"""
import json
import re
import sys

ORDER = ["o1-slow", "o2-fast-fail", "o3-mid", "o4-slow-again", "o5-no-expect"]
STATES = ["supported", "contradicted", "supported", "supported", "contradicted"]
RESULTS = [
    {"result": "pass", "exit_code": 0},
    {"result": "fail", "exit_code": 3},
    {"result": "pass", "exit_code": 0},
    {"result": "pass", "exit_code": 0},
    {"result": "fail", "exit_code": 0, "note": "expected output missing", "output_tail": "nope"},
]
ATONCE = re.compile(r"at a time|at once", re.I)
DROP = {"id", "contract_id", "attempt_id", "runner_id", "issued_at", "collected_at",
        "frozen_at", "duration_ms", "jobs"}
problems = []


def strip(x):
    if isinstance(x, dict):
        return {k: strip(v) for k, v in x.items() if k not in DROP}
    if isinstance(x, list):
        return [strip(v) for v in x]
    return x


def load(name, path, serial):
    try:
        with open(path) as f:
            d = json.load(f)
        ev = d["predicate"]["evidence"]
        v = d["predicate"]["verdict"]
    except Exception as e:
        problems.append(f"{name}: no in-toto statement with evidence and a verdict ({e!r})")
        return None
    ids = [e["id"] for e in ev]
    if ids != sorted(ids):
        problems.append(f"{name}: the evidence is not listed by id: {ids}")
    by_id = sorted(ev, key=lambda e: e["id"])
    got = [e["obligation_id"] for e in by_id]
    if got != ORDER:
        problems.append(f"{name}: evidence ids follow {got}, want the contract's order {ORDER}")
    else:
        for e, want in zip(by_id, RESULTS):
            obs = {k: v for k, v in e["observation"].items() if k not in ("duration_ms", "jobs")}
            if obs != want:
                problems.append(f"{name}: {e['obligation_id']} observed {obs}, want {want}")
    listed = [o["obligation_id"] for o in v["obligations"]]
    if listed != ORDER:
        problems.append(f"{name}: the verdict lists {listed}, want {ORDER}")
    elif [o["state"] for o in v["obligations"]] != STATES:
        problems.append(f"{name}: states {[o['state'] for o in v['obligations']]}, want {STATES}")
    if v.get("decision") != "accept":
        problems.append(f"{name}: decision {v.get('decision')}, want accept")
    jobs = [e["observation"].get("jobs") for e in by_id]
    if not all(isinstance(j, int) and (j == 1 if serial else j > 1) for j in jobs):
        problems.append(f"{name}: the observations' jobs are {jobs}, want {'1' if serial else 'above 1'} in each")
    said = [l for l in v.get("limitations") or [] if ATONCE.search(l)]
    if len(said) != (0 if serial else 1):
        problems.append(f"{name}: {len(said)} limitations say how many checks ran at once, "
                        f"want {0 if serial else 1}: {said}")
    v["limitations"] = [l for l in v.get("limitations") or [] if not ATONCE.search(l)]
    known = {e["id"]: e for e in ev}
    for o in v["obligations"]:
        named = []
        for i in o.get("evidence_ids", []):
            e = known.get(i)
            if e is None or e["obligation_id"] != o["obligation_id"]:
                problems.append(f"{name}: {o['obligation_id']} names evidence {i}, which is not its own")
            named.append([e["obligation_id"], e["procedure_id"]] if e else None)
        o["evidence_ids"] = named
    print(f"{name}: {v.get('decision')}; evidence by id: {got}; jobs: {jobs}")
    return strip(d)


def diff(x, y, path="$"):
    if type(x) is not type(y):
        return [f"{path}: {json.dumps(x)[:100]} vs {json.dumps(y)[:100]}"]
    if isinstance(x, dict):
        out = []
        for k in sorted(set(x) | set(y)):
            if k not in x or k not in y:
                out.append(f"{path}.{k}: only in {'the --jobs 1 run' if k in y else 'the default run'}")
            else:
                out += diff(x[k], y[k], f"{path}.{k}")
        return out
    if isinstance(x, list):
        if len(x) != len(y):
            return [f"{path}: {len(x)} items vs {len(y)}"]
        return [d for i, (u, v) in enumerate(zip(x, y)) for d in diff(u, v, f"{path}[{i}]")]
    return [] if x == y else [f"{path}: {json.dumps(x)[:100]} vs {json.dumps(y)[:100]}"]


a = load("default", sys.argv[1], False)
b = load("--jobs 1", sys.argv[2], True)
if a is not None and b is not None:
    d = diff(a, b)
    if d:
        problems.append("the default and --jobs 1 records differ (default vs --jobs 1): " + "; ".join(d[:6]))
for p in problems:
    print("FAIL:", p)
sys.exit(1 if problems else 0)
