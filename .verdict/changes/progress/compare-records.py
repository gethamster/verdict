"""compare-records.py QUIET OTHER [NAME]: compare two in-toto statements for
the same files and contract (same-record.sh): QUIET from a run with -q (no
progress shown) and OTHER from a run that showed progress, or each read back
from a store with `show --format in-toto`.

Prints one line per problem and exits 1 if there is any:
- in each, the evidence is listed by id, and its ids follow the contract's
  obligation order; the verdict lists the obligations in that order, and
  each one's evidence ids name evidence for that obligation;
- in each, the decision is accept and the states and observations are the
  expected ones: the result and exit code, `jobs` 1 (the contract does not
  say `parallel = true`), and for a failed check that printed, its last
  lines as `output_tail` (an observation with any other field fails);
- after dropping ids, timestamps, durations, the attempt id and the runner
  id (which names the attempt), and replacing evidence ids with the
  obligation and check they name, the two statements are equal: same
  fields, same values, same limitations.
"""
import json
import sys

ORDER = ["o1-slow", "o2-fast-fail", "o3-mid", "o4-slow-again", "o5-no-expect"]
STATES = ["supported", "contradicted", "supported", "supported", "contradicted"]
RESULTS = [
    {"result": "pass", "exit_code": 0, "jobs": 1},
    {"result": "fail", "exit_code": 3, "jobs": 1},
    {"result": "pass", "exit_code": 0, "jobs": 1},
    {"result": "pass", "exit_code": 0, "jobs": 1},
    {"result": "fail", "exit_code": 0, "jobs": 1, "note": "expected output missing", "output_tail": "nope"},
]
DROP = {"id", "contract_id", "attempt_id", "runner_id", "issued_at", "collected_at",
        "frozen_at", "duration_ms", "commit"}
problems = []
label = sys.argv[3] if len(sys.argv) > 3 else "records"


def strip(x):
    if isinstance(x, dict):
        return {k: strip(v) for k, v in x.items() if k not in DROP}
    if isinstance(x, list):
        return [strip(v) for v in x]
    return x


def load(name, path):
    try:
        with open(path) as f:
            d = json.load(f)
        ev = d["predicate"]["evidence"]
        v = d["predicate"]["verdict"]
    except Exception as e:  # noqa: BLE001
        problems.append(f"{label}, {name}: no in-toto statement with evidence and a verdict ({e!r})")
        return None
    ids = [e["id"] for e in ev]
    if ids != sorted(ids):
        problems.append(f"{label}, {name}: the evidence is not listed by id: {ids}")
    by_id = sorted(ev, key=lambda e: e["id"])
    got = [e["obligation_id"] for e in by_id]
    if got != ORDER:
        problems.append(f"{label}, {name}: evidence ids follow {got}, want the contract's order {ORDER}")
    else:
        for e, w in zip(by_id, RESULTS):
            obs = {k: v for k, v in e["observation"].items() if k != "duration_ms"}
            if obs != w:
                problems.append(f"{label}, {name}: {e['obligation_id']} observed {obs}, want {w}")
    listed = [o["obligation_id"] for o in v["obligations"]]
    if listed != ORDER:
        problems.append(f"{label}, {name}: the verdict lists {listed}, want {ORDER}")
    elif [o["state"] for o in v["obligations"]] != STATES:
        problems.append(f"{label}, {name}: states {[o['state'] for o in v['obligations']]}, want {STATES}")
    if v.get("decision") != "accept":
        problems.append(f"{label}, {name}: decision {v.get('decision')}, want accept")
    known = {e["id"]: e for e in ev}
    for o in v["obligations"]:
        named = []
        for i in o.get("evidence_ids", []):
            e = known.get(i)
            if e is None or e["obligation_id"] != o["obligation_id"]:
                problems.append(f"{label}, {name}: {o['obligation_id']} names evidence {i}, which is not its own")
            named.append([e["obligation_id"], e["procedure_id"]] if e else None)
        o["evidence_ids"] = named
    print(f"{label}, {name}: {v.get('decision')}; evidence by id: {got}; limitations: {v.get('limitations')}")
    return strip(d)


def diff(x, y, path="$"):
    if type(x) is not type(y):
        return [f"{path}: {json.dumps(x)[:100]} vs {json.dumps(y)[:100]}"]
    if isinstance(x, dict):
        out = []
        for k in sorted(set(x) | set(y)):
            if k not in x or k not in y:
                out.append(f"{path}.{k}: only in the {'run with progress' if k in y else '-q run'}")
            else:
                out += diff(x[k], y[k], f"{path}.{k}")
        return out
    if isinstance(x, list):
        if len(x) != len(y):
            return [f"{path}: {len(x)} items vs {len(y)}: {json.dumps(x)[:150]} vs {json.dumps(y)[:150]}"]
        return [d for i, (u, v) in enumerate(zip(x, y)) for d in diff(u, v, f"{path}[{i}]")]
    return [] if x == y else [f"{path}: {json.dumps(x)[:100]} vs {json.dumps(y)[:100]}"]


a = load("-q", sys.argv[1])
b = load("with progress", sys.argv[2])
if a is not None and b is not None:
    d = diff(a, b)
    if d:
        problems.append(f"{label}: the -q and progress records differ (-q vs progress): " + "; ".join(d[:6]))
for p in problems:
    print("FAIL:", p)
sys.exit(1 if problems else 0)
