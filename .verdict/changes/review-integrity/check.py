"""Exercise the public CLI on disposable records. Never open the user's store."""
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing

CONTRACT = """
project = "fixture"
thread = "review"
version = 1

[[check]]
id = "read"
run = "echo read >> ../calls && grep -q ok input"
inputs = ["input"]

[[check]]
id = "extra"
run = "echo extra >> ../calls && exit 1"

[[obligation]]
id = "present"
check = "read"
claim = "The input is present."
falsifier = "No input."

[[obligation]]
id = "content"
check = "read"
claim = "The input contains ok."
falsifier = "Expected text absent."

[[obligation]]
id = "advice"
check = "extra"
claim = "The suggestion passes."
falsifier = "Nonzero exit."
mandatory = false
"""

binary = Path(sys.argv[1]).resolve()
errors = []


def cli(command, *options, code=0, invalid=None, details=()):
    args = [binary, command, *options]
    if "--input" not in options:
        args += ["--contract", ".verdict/contract.toml", "--store", f"sqlite://{store}"]
    p = subprocess.run(args, cwd=project, capture_output=True, text=True, timeout=30,
                       env={"HOME": str(root), "PATH": os.environ["PATH"],
                            "GIT_CEILING_DIRECTORIES": str(root)})
    if invalid:
        output = (p.stdout + p.stderr).lower()
        pass_shown = re.search(r'"(?:decision|verdict)"\s*:\s*"(?:accept|passed)"', output)
        if (p.returncode not in (1, 2, 3, 4) or pass_shown or not output.strip()
                or not all(re.search(pattern, output) for pattern in details)):
            result = "reported success" if pass_shown else output[:140]
            errors.append(f"{command} {invalid}: exit {p.returncode}, {result}")
    elif p.returncode != code:
        raise SystemExit(f"{command} expected {code}, got {p.returncode}: {p.stderr} {p.stdout}")
    return p.stdout


def damaged_copy(name, sql, expected_ids=None):
    shutil.copyfile(seed, store)
    with closing(sqlite3.connect(store)) as db:
        # Simulate damaged storage on this disposable copy only.
        triggers = db.execute("""
            SELECT name, sql FROM sqlite_master WHERE type='trigger'
            AND tbl_name IN ('verdict_obligations', 'eval_contracts', 'evidence')
        """).fetchall()
        for trigger, _ in triggers:
            db.execute(f'DROP TRIGGER "{trigger}"')
        db.executescript(sql)
        for _, definition in triggers:
            db.execute(definition)
        assert db.total_changes > 0, name
        if expected_ids is not None:
            rows = db.execute("SELECT obligation_id FROM verdict_obligations ORDER BY obligation_id")
            ids = [row[0] for row in rows]
            assert ids == expected_ids, (name, ids)


def damage(name, sql, *details, expected_ids=None):
    for command in ("show", "status", "run"):
        damaged_copy(name, sql, expected_ids)
        cli(command, "--json", invalid=name, details=details)


def coverage():
    original_ids = sorted(row["obligation_id"] for row in first["obligations"])
    assert original_ids == ["advice", "content", "present"], original_ids
    missing = r"missing|omitt|absent|not found|no (?:row|result)"
    repeated = r"duplicat|repeat|twice|more than once|multiple"
    unknown = r"unknown|foreign|unrecognized|not in (?:the )?(?:frozen )?contract"
    drop = "DELETE FROM verdict_obligations WHERE obligation_id='content';"
    damage("missing mandatory", drop, missing, "content")
    damage("missing optional", drop.replace("content", "advice"), missing, "advice")
    damage("empty", "DELETE FROM verdict_obligations")
    damage("repeated", """
        INSERT INTO verdict_obligations
            (verdict_id,tenant_id,obligation_id,state,evidence_ids,reason)
        SELECT verdict_id,tenant_id,obligation_id,state,evidence_ids,reason
        FROM verdict_obligations WHERE obligation_id='content'
    """, repeated, "content")
    damage("same count, duplicate 'present' and missing 'content'", """
        UPDATE verdict_obligations SET obligation_id='present' WHERE obligation_id='content'
    """, repeated, r"\bpresent\b", expected_ids=["advice", "present", "present"])
    damage("same count, distinct IDs with unknown 'other' replacing 'content'", """
        UPDATE verdict_obligations SET obligation_id='other' WHERE obligation_id='content'
    """, unknown, r"\bother\b", expected_ids=["advice", "other", "present"])
    # The stored lists still agree with one another, but the freeze did not change.
    damage("same omission in contract and result", drop + """
        UPDATE eval_contracts SET obligations=json_remove(obligations,'$[1]')
    """)


def evidence():
    damage("contradiction", """
        UPDATE verdict_obligations SET state='contradicted' WHERE obligation_id='content'
    """)
    damage("failed observation", """
        UPDATE evidence SET observation=json_set(observation,'$.result','fail')
        WHERE obligation_id='content'
    """)
    damage("decision disagrees with both state and evidence", """
        UPDATE evidence SET observation=json_set(observation,'$.result','fail','$.exit_code',1)
        WHERE obligation_id='content';
        UPDATE verdict_obligations SET state='contradicted' WHERE obligation_id='content'
    """)
    damage("no support", """
        UPDATE verdict_obligations SET evidence_ids='[]' WHERE obligation_id='content'
    """)
    damage("wrong obligation", """
        UPDATE verdict_obligations SET evidence_ids=(
            SELECT evidence_ids FROM verdict_obligations WHERE obligation_id='present'
        ) WHERE obligation_id='content'
    """)
    damage("wrong producer", "UPDATE evidence SET procedure_id='other'")
    damage("wrong environment", "UPDATE evidence SET environment_id='other'")
    damage("stale", "UPDATE evidence SET artifact_match=0")
    shutil.copyfile(seed, store)
    cli("run", "--no-reuse")
    shutil.copyfile(store, seed)
    damage("same files, wrong revision", """
        UPDATE verdict_obligations SET evidence_ids=(
            SELECT evidence_ids FROM verdict_obligations
            WHERE verdict_id=1 AND obligation_id='content'
        ) WHERE verdict_id=2 AND obligation_id='content'
    """)


def saved():
    path = root / "saved.json"

    def read(doc, invalid=None):
        path.write_text(json.dumps(doc))
        cli("status", "--input", str(path), "--json", invalid=invalid)

    doc = json.loads(cli("status", "--json"))
    read(doc)
    for row in doc["obligations"]:
        if row["mandatory"]:
            del row["mandatory"]
    read(doc)
    doc = json.loads(cli("status", "--json"))
    for row in doc["obligations"]:
        if row["id"] == "content":
            row["id"] = "present"
    read(doc, "duplicate saved IDs")
    doc = json.loads(cli("status", "--json"))
    for row in doc["obligations"]:
        row["mandatory"] = False
    read(doc, "no mandatory obligation")


def reuse():
    def run(calls, *options, code=0):
        log.write_text("")
        verdict = json.loads(cli("run", "--json", *options, code=code))
        assert log.read_text().split() == calls, (options, calls, log.read_text())
        assert verdict["decision"] == ("accept" if code == 0 else "reject")
        cli("show", "--json", code=code)
        cli("status", "--json", code=code)
        return verdict

    assert run([])["id"] == first["id"]
    (project / "unrelated").touch()
    assert run(["extra"])["id"] != first["id"]
    run(["read", "extra"], "--no-reuse")
    (project / "input").write_text("bad")
    run(["read", "extra"], code=1)
    (project / "unrelated").write_text("changed")
    run(["read", "extra"], code=1)


def exit_code():
    for name, edit in (
        ("pass with exit 7", "json_set(observation,'$.exit_code',7)"),
        ("pass without exit code", "json_remove(observation,'$.exit_code')"),
    ):
        sql = f"UPDATE evidence SET observation={edit} WHERE procedure_id='read'"
        damage(name, sql)

        # Start again with the damaged evidence and change only an unrelated file.
        damaged_copy(name, sql)
        unrelated = project / "unrelated"
        unrelated.touch()
        log.write_text("")
        fresh = json.loads(cli("run", "--json"))
        if log.read_text().split() != ["read", "extra"]:
            errors.append(f"{name}: expected a fresh check, ran {log.read_text().split()}")
        assert fresh["decision"] == "accept" and fresh["id"] != first["id"], fresh
        assert json.loads(cli("show", "--json"))["id"] == fresh["id"]
        assert json.loads(cli("status", "--json"))["verdict"] == "passed"
        unrelated.unlink()


with tempfile.TemporaryDirectory() as folder:
    root = Path(folder).resolve()
    project = root / "project"
    seed, store, log = root / "seed.db", root / "test.db", root / "calls"
    (project / ".verdict").mkdir(parents=True)
    (project / ".verdict/contract.toml").write_text(CONTRACT)
    (project / "input").write_text("ok")
    cli("freeze")
    first = json.loads(cli("run", "--json"))
    assert first["decision"] == "accept"
    assert json.loads(cli("show", "--json"))["id"] == first["id"]
    assert json.loads(cli("status", "--json"))["verdict"] == "passed"
    shutil.copyfile(store, seed)
    scenario = sys.argv[2]
    {"coverage": coverage, "evidence": evidence, "saved": saved,
     "reuse": reuse, "exit-code": exit_code}[scenario]()
    if errors:
        raise SystemExit("\n".join(errors))
    print(f"PASS {scenario}")
