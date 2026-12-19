"""Check the public derive and prove commands in disposable projects."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib

EMPTY = {"id": "empty", "claim": "Use the team account when the connection is empty.",
         "when": {"connection": ""}, "expect": {"account": "team"}}
PERSONAL = {"id": "personal", "claim": "Preserve a personal connection.",
            "when": {"connection": "personal"}, "expect": {"account": "personal"}}
DECISION = {"id": "account-selection", "revision": "r1", "standing": "accepted",
            "rules": [EMPTY, PERSONAL]}
MODEL = {"rules": [{"when": r["when"], "then": r["expect"]} for r in (PERSONAL, EMPTY)],
         "otherwise": {"account": "none"}}
CONTRACT = """
project = "accounts"
thread = "selection"
version = 7

[[check]]
id = "baseline"
run = "echo ran > called"
timeout_secs = 17

[[obligation]]
id = "baseline"
claim = "The command starts."
falsifier = "Startup fails."
check = "baseline"
decision_ref = "startup@r2"
"""


def encoded(value):
    # In Python, True == 1 and False == 0. Preserve JSON types in the oracle.
    return json.dumps(value, sort_keys=True, allow_nan=False)


def cli(*args, code=0):
    p = subprocess.run([binary, *args], cwd=root, capture_output=True, text=True, timeout=30,
                       env={"HOME": str(root), "PATH": os.environ["PATH"],
                            "GIT_CEILING_DIRECTORIES": str(root)})
    assert p.returncode == code, (args, code, p.returncode, p.stdout[:500], p.stderr[:500])
    assert not (root / "called").exists(), "the proposal ran the existing check"
    return p.stdout


def invoke(command, decision, model=None, *options, code=0):
    (root / "decision.json").write_text(encoded(decision))
    args = [command, "decision.json"]
    if model is not None:
        (root / "selection-table.json").write_text(encoded(model))
        if command == "derive":
            args.append("--model")
        args.append("selection-table.json")
    before = {p: p.read_bytes() for p in root.rglob("*") if p.is_file()}
    result = cli(*args, *options, code=code)
    for path, contents in before.items():
        assert path.read_bytes() == contents, f"changed {path.name}"
    return result


def derive():
    for rev in ("r1", "r2"):
        decision = dict(DECISION, revision=rev)
        result = json.loads(invoke("derive", decision, None, "--json"))
        assert result["decision"]["id"] == decision["id"] and result["decision"]["revision"] == rev
        rows = result["obligations"]
        assert len(rows) == len(decision["rules"]), rows
        for rule in decision["rules"]:
            row, = [r for r in rows if r["id"] == rule["id"]]
            assert encoded({key: row[key] for key in rule}) == encoded(rule), row
            assert isinstance(row["falsifier"], str) and row["falsifier"].strip(), row
            assert row["decision_ref"] == f"account-selection@{rev}", row
            assert row["matches"] == [], row

    linked = CONTRACT.replace('id = "baseline"\nclaim', 'id = "empty"\nclaim')
    linked = linked.replace("The command starts.", EMPTY["claim"]).replace("startup@r2", "account-selection@r1")
    (root / "base.toml").write_text(linked)
    result = json.loads(invoke("derive", DECISION, None, "--contract", "base.toml", "--json"))
    row, = [r for r in result["obligations"] if r["id"] == "empty"]
    assert isinstance(row["matches"], list) and '"empty"' in encoded(row["matches"]), row
    for item in [result, row, *row["matches"]]:
        if isinstance(item, dict):
            for key in ("covered", "verified", "proven"):
                assert item.get(key) is not True, item
            for key in ("status", "result", "coverage"):
                assert item.get(key) not in ("covered", "verified", "proven", "passed"), item


def invalid():
    bad = [dict(DECISION, standing="proposed"), dict(DECISION, rules=[]),
           {k: v for k, v in DECISION.items() if k != "revision"},
           dict(DECISION, revision=""), dict(DECISION, id="")]
    for change in ({"when": {"connection": [""]}}, {"expect": "team"},
                   {"when": {"n": 1.5}}, {"when": {"n": 9007199254740992}}):
        bad.append(dict(DECISION, rules=[dict(EMPTY, **change)]))
    # These rules disagree on at least one joint input, despite different conditions.
    for condition in ({"connection": "", "admin": True}, {"region": "west"}):
        bad.append(dict(DECISION, rules=[EMPTY, dict(PERSONAL, when=condition)]))
    for decision in bad:
        invoke("derive", decision, None, "--json", code=3)
        invoke("prove", decision, MODEL, "--json", code=3)
    for model in ({"rules": MODEL["rules"]}, dict(MODEL, otherwise=False),
                  dict(MODEL, rules=[{"when": {"connection": []}, "then": {}}])):
        invoke("prove", DECISION, model, "--json", code=3)


def applies(rule, value):
    return all(k in value and encoded(value[k]) == encoded(v) for k, v in rule["when"].items())


def proof(decision, model, code):
    result = json.loads(invoke("prove", decision, model, "--json", code=code))
    for key in ("id", "revision"):
        assert result["decision"][key] == decision[key], result
    assert result["scope"] == "model", result
    if code == 0:
        assert result["result"] == "verified" and not result.get("counterexample"), result
        return
    assert result["result"] == "counterexample", result
    witness = result["counterexample"]
    value = witness["input"]
    assert isinstance(value, dict), witness
    required = [r["expect"] for r in decision["rules"] if applies(r, value)]
    actual = next((r["then"] for r in model["rules"] if applies(r, value)), model["otherwise"])
    assert required and all(encoded(x) == encoded(witness["expected"]) for x in required), witness
    assert encoded(actual) == encoded(witness["actual"]) != encoded(witness["expected"]), witness


def prove():
    proof(DECISION, MODEL, 0)
    override = {"when": {"connection": "", "admin": True, "region": "west"},
                "then": {"account": "unauthorized"}}
    proof(DECISION, dict(MODEL, rules=[override, *MODEL["rules"]]), 1)
    proof(DECISION, dict(MODEL, rules=[*MODEL["rules"], override]), 0)
    # A second applicable requirement can agree with the first.
    narrow = dict(EMPTY, id="regional", when={"connection": "", "region": "west"})
    proof(dict(DECISION, rules=[EMPTY, narrow]), MODEL, 0)
    proof(DECISION, dict(MODEL, rules=MODEL["rules"][1:]), 1)


def values():
    scalars = ["", None, False, 0, "0", True, 1, "1"]
    rules = [dict(EMPTY, id=f"case-{i}", claim=f"Preserve value {encoded(value)}.",
                  when={"value": value}, expect={"copy": value})
             for i, value in enumerate(scalars)]
    decision = dict(DECISION, rules=rules)
    branches = [{"when": r["when"], "then": r["expect"]} for r in rules]
    model = {"rules": branches, "otherwise": {"copy": "absent"}}
    proof(decision, model, 0)
    for index in (0, 1, 2, 3, 4):
        proof(decision, dict(model, rules=branches[:index] + branches[index + 1:]), 1)
    # An omitted condition allows objects with the field missing or with other values.
    for value in ("", None):
        branch = {"when": {"connection": "", "tag": value}, "then": EMPTY["expect"]}
        proof(dict(DECISION, rules=[EMPTY]), dict(MODEL, rules=[branch]), 1)
    for output in ({"copy": 0}, {"copy": False, "extra": True}):
        wrong = dict(branches[2], then=output)
        proof(decision, dict(model, rules=[wrong, *branches]), 1)


def next_contract():
    source = root / "base.toml"
    source.write_text(CONTRACT)
    options = ("--contract", "base.toml", "--format", "toml")
    text = invoke("derive", DECISION, MODEL, *options)
    original, proposed = tomllib.loads(CONTRACT), tomllib.loads(text)
    assert proposed["version"] == original["version"] + 1, proposed
    for field in ("project", "thread"):
        assert proposed[field] == original[field], proposed
    for field in ("check", "obligation"):
        for existing in original[field]:
            row, = [r for r in proposed[field] if r["id"] == existing["id"]]
            assert all(row.get(k) == v for k, v in existing.items()), row
    (root / "next.toml").write_text(text)
    validation = json.loads(cli("extends", "base.toml", "next.toml", "--json"))
    assert validation["extends"] is True, validation
    for rule in DECISION["rules"]:
        row, = [r for r in proposed["obligation"] if r["id"] == rule["id"]]
        assert row["claim"] == rule["claim"] and row["decision_ref"] == "account-selection@r1", row
        assert row.get("mandatory", True) is True and row["falsifier"].strip(), row
        check, = [c for c in proposed["check"] if c["id"] == row["check"]]
        assert "selection-table.json" in check["run"], check
    source.write_text(CONTRACT.replace('id = "baseline"\nclaim', 'id = "empty"\nclaim'))
    invoke("derive", DECISION, MODEL, *options, code=3)


binary = Path(sys.argv[1]).resolve()
scenario = sys.argv[2]
with tempfile.TemporaryDirectory() as folder:
    root = Path(folder).resolve()
    {"derive": derive, "invalid": invalid, "prove": prove, "values": values,
     "next": next_contract}[scenario]()
print("PASS", scenario)
