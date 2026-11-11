"""verdict.py FILE [--name NAME] [--markdown] [checks...]: check one verdict.

FILE is what `oss-verdict run` or `show` printed: an in-toto statement
(--format in-toto), the verdict record (--format json), or, with --markdown,
the Markdown view. Prints one summary line, then one "FAIL: ..." line per
problem, and exits 1 if there is any.

Checks (each optional, some repeatable):
  --decision D           the decision is D (accept, reject, ...).
  --ob ID=STATE[:N]      obligation ID has state STATE and, if N is given,
                         exactly N evidence ids. Repeatable. Not with --markdown.
  --checks A,B|-         in-toto only: the checks the weighed evidence names
                         (procedure_id), as a set, are exactly these ("-": none).
  --result CHECK=R       in-toto only: every piece of evidence from CHECK has
                         observation.result R (pass or fail). Repeatable.
  --stopped A,B          the verdict says the run stopped early: some
                         limitation (with --markdown, some line) contains
                         "stopped early", in any case, and those entries
                         together name every check listed, as whole words.
  --ran C,D              with --stopped: no such entry names these checks,
                         which ran to their end and did not stop the run.
  --no-stop              no limitation (or line) says "stopped early",
                         "fail-fast" or "fail fast", in any case.
"""
import argparse
import json
import re
import sys

ap = argparse.ArgumentParser()
ap.add_argument("file")
ap.add_argument("--name", default="verdict")
ap.add_argument("--markdown", action="store_true")
ap.add_argument("--decision")
ap.add_argument("--ob", action="append", default=[])
ap.add_argument("--checks")
ap.add_argument("--result", action="append", default=[])
ap.add_argument("--stopped")
ap.add_argument("--ran")
ap.add_argument("--no-stop", action="store_true")
a = ap.parse_args()
name = a.name
problems = []


def ids(s):
    return [x for x in (s or "").split(",") if x and x != "-"]


def word(check):
    return re.compile(r"(?<![A-Za-z0-9_-])" + re.escape(check) + r"(?![A-Za-z0-9_-])")


STOPPED = re.compile(r"stopped\s+early", re.I)
FAILFAST = re.compile(r"stopped\s+early|fail[-_ ]?fast", re.I)

try:
    text = open(a.file, encoding="utf-8").read()
except OSError as e:
    print(f"FAIL: {name}: cannot read {a.file}: {e}")
    sys.exit(1)

evidence = None
if a.markdown:
    m = re.search(r"^## oss-verdict: (.+)$", text, re.M)
    decision = m.group(1).strip().lower().replace(" ", "_") if m else None
    entries = text.splitlines()
    rows = {}
    if decision is None:
        problems.append(f"{name}: no Markdown verdict on stdout: {text[:200]!r}")
else:
    try:
        d = json.loads(text)
        if "predicate" in d:
            v = d["predicate"]["verdict"]
            evidence = d["predicate"]["evidence"]
        else:
            v = d
        decision = v["decision"]
        entries = list(v.get("limitations") or [])
        rows = {o["obligation_id"]: o for o in v["obligations"]}
    except Exception as e:  # noqa: BLE001
        print(f"FAIL: {name}: no verdict in {a.file} ({e!r}): {text[:200]!r}")
        sys.exit(1)

said = [e for e in entries if STOPPED.search(e)]
summary = f"{name}: {decision}"
if rows:
    summary += "; " + ", ".join(
        f"{k} {o['state']} ({len(o.get('evidence_ids') or [])} evidence)" for k, o in rows.items())
if evidence is not None:
    summary += "; evidence from " + (",".join(sorted({e.get("procedure_id") or "?" for e in evidence})) or "-")
summary += "; stopped-early entries: " + (json.dumps(said)[:400] if said else "none")
print(summary)

if a.decision and decision != a.decision:
    problems.append(f"{name}: decision {decision}, want {a.decision}")

for spec in a.ob:
    oid, _, rest = spec.partition("=")
    state, _, n = rest.partition(":")
    o = rows.get(oid)
    if o is None:
        problems.append(f"{name}: the verdict has no row for obligation {oid}")
        continue
    if o["state"] != state:
        problems.append(f"{name}: obligation {oid} is {o['state']}, want {state}")
    got = len(o.get("evidence_ids") or [])
    if n and got != int(n):
        problems.append(f"{name}: obligation {oid} weighed {got} evidence, want {n}")

if a.checks is not None:
    if evidence is None:
        problems.append(f"{name}: --checks needs an in-toto statement")
    else:
        got = sorted({e.get("procedure_id") for e in evidence})
        if got != sorted(ids(a.checks)):
            problems.append(f"{name}: evidence was recorded for checks {got or '[]'}, want {sorted(ids(a.checks))}")

for spec in a.result:
    check, _, want = spec.partition("=")
    for e in evidence or []:
        if e.get("procedure_id") == check and e["observation"].get("result") != want:
            problems.append(f"{name}: evidence from {check} has result {e['observation'].get('result')}, want {want}")

if a.stopped is not None:
    if not said:
        problems.append(f"{name}: nothing in the verdict says the run stopped early "
                        f"(want a {'line' if a.markdown else 'limitation'} with \"stopped early\")")
    else:
        joined = "\n".join(said)
        missing = [c for c in ids(a.stopped) if not word(c).search(joined)]
        if missing:
            problems.append(f"{name}: the stopped-early note does not name the checks that did not run: {missing}")
        wrong = [c for c in ids(a.ran) if word(c).search(joined)]
        if wrong:
            problems.append(f"{name}: the stopped-early note names checks that ran to their end: {wrong}")

if a.no_stop:
    noted = [e for e in entries if FAILFAST.search(e)]
    if noted:
        problems.append(f"{name}: the verdict says the run stopped early or ran fail-fast, but nothing "
                        f"was stopped: {json.dumps(noted)[:300]}")

for p in problems:
    print("FAIL:", p)
sys.exit(1 if problems else 0)
