"""compare-records.py SCENARIO NORMAL FAILFAST: compare two in-toto statements
that `oss-verdict run --format in-toto` printed for the same files and
contract (same-record.sh), one from a run without --fail-fast and one from a
run with it, with the same number of jobs.

SCENARIO is `accept` or `reject-last` and says what both must show. Prints
one line per problem and exits 1 if there is any:
- in each, the evidence is listed by id, and its ids follow the contract's
  obligation order; the verdict lists the obligations in that order, and
  each one's evidence ids name evidence for that obligation;
- in each, the decision, states and observations are the expected ones
  (but for `duration_ms` and `jobs`, which the two must still agree on);
- after dropping ids, timestamps, durations, the attempt id and the runner
  id (which names the attempt), and replacing evidence ids with the
  obligation and check they name, the two statements are equal. So the
  --fail-fast run's limitations are the normal run's: nothing says it
  stopped early, since nothing was stopped.
"""
import json
import sys

SCENARIOS = {
    "accept": {
        "decision": "accept",
        "order": ["o1-slow", "o2-fast-fail", "o3-mid", "o4-slow-again", "o5-no-expect"],
        "states": ["supported", "contradicted", "supported", "supported", "contradicted"],
        "results": [
            {"result": "pass", "exit_code": 0},
            {"result": "fail", "exit_code": 3},
            {"result": "pass", "exit_code": 0},
            {"result": "pass", "exit_code": 0},
            {"result": "fail", "exit_code": 0, "note": "expected output missing", "output_tail": "nope"},
        ],
    },
    "reject-last": {
        "decision": "reject",
        "order": ["r1-first", "r2-opt", "r3-last"],
        "states": ["supported", "contradicted", "contradicted"],
        "results": [
            {"result": "pass", "exit_code": 0},
            {"result": "fail", "exit_code": 2},
            {"result": "fail", "exit_code": 1},
        ],
    },
}
DROP = {"id", "contract_id", "attempt_id", "runner_id", "issued_at", "collected_at",
        "frozen_at", "duration_ms"}
problems = []
scenario = sys.argv[1]
want = SCENARIOS[scenario]
ORDER, STATES, RESULTS = want["order"], want["states"], want["results"]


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
        problems.append(f"{scenario}, {name}: no in-toto statement with evidence and a verdict ({e!r})")
        return None
    ids = [e["id"] for e in ev]
    if ids != sorted(ids):
        problems.append(f"{scenario}, {name}: the evidence is not listed by id: {ids}")
    by_id = sorted(ev, key=lambda e: e["id"])
    got = [e["obligation_id"] for e in by_id]
    if got != ORDER:
        problems.append(f"{scenario}, {name}: evidence ids follow {got}, want the contract's order {ORDER}")
    else:
        for e, w in zip(by_id, RESULTS):
            obs = {k: v for k, v in e["observation"].items() if k not in ("duration_ms", "jobs")}
            if obs != w:
                problems.append(f"{scenario}, {name}: {e['obligation_id']} observed {obs}, want {w}")
    listed = [o["obligation_id"] for o in v["obligations"]]
    if listed != ORDER:
        problems.append(f"{scenario}, {name}: the verdict lists {listed}, want {ORDER}")
    elif [o["state"] for o in v["obligations"]] != STATES:
        problems.append(f"{scenario}, {name}: states {[o['state'] for o in v['obligations']]}, want {STATES}")
    if v.get("decision") != want["decision"]:
        problems.append(f"{scenario}, {name}: decision {v.get('decision')}, want {want['decision']}")
    known = {e["id"]: e for e in ev}
    for o in v["obligations"]:
        named = []
        for i in o.get("evidence_ids", []):
            e = known.get(i)
            if e is None or e["obligation_id"] != o["obligation_id"]:
                problems.append(f"{scenario}, {name}: {o['obligation_id']} names evidence {i}, which is not its own")
            named.append([e["obligation_id"], e["procedure_id"]] if e else None)
        o["evidence_ids"] = named
    print(f"{scenario}, {name}: {v.get('decision')}; evidence by id: {got}; limitations: {v.get('limitations')}")
    return strip(d)


def diff(x, y, path="$"):
    if type(x) is not type(y):
        return [f"{path}: {json.dumps(x)[:100]} vs {json.dumps(y)[:100]}"]
    if isinstance(x, dict):
        out = []
        for k in sorted(set(x) | set(y)):
            if k not in x or k not in y:
                out.append(f"{path}.{k}: only in {'the --fail-fast run' if k in y else 'the normal run'}")
            else:
                out += diff(x[k], y[k], f"{path}.{k}")
        return out
    if isinstance(x, list):
        if len(x) != len(y):
            return [f"{path}: {len(x)} items vs {len(y)}: {json.dumps(x)[:150]} vs {json.dumps(y)[:150]}"]
        return [d for i, (u, v) in enumerate(zip(x, y)) for d in diff(u, v, f"{path}[{i}]")]
    return [] if x == y else [f"{path}: {json.dumps(x)[:100]} vs {json.dumps(y)[:100]}"]


a = load("normal", sys.argv[2])
b = load("--fail-fast", sys.argv[3])
if a is not None and b is not None:
    d = diff(a, b)
    if d:
        problems.append(f"{scenario}: the normal and --fail-fast records differ (normal vs --fail-fast): "
                        + "; ".join(d[:6]))
for p in problems:
    print("FAIL:", p)
sys.exit(1 if problems else 0)
