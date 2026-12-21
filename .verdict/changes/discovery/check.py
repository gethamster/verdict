"""Compare two temporary executables using only the public discover command."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


PROGRAM = r"""
import json
from pathlib import Path
import sys

assert sys.argv[1:] == (["--label", "two words"] if mode == "seed" else [])
item = json.load(sys.stdin)
path = Path(__file__)
after = path.name == "after"
with path.with_suffix(".jsonl").open("a") as log:
    print(json.dumps(item), file=log)
if mode == "error" and after:
    sys.exit(7)
if mode == "unstable" and after and item == {}:
    marker = path.with_suffix(".count")
    count = int(marker.read_text()) + 1 if marker.exists() else 1
    marker.write_text(str(count))
    print(json.dumps({"value": count}))
else:
    different = ((mode == "seed" and item == {"options": {"text": "hello", "tags": ["a"]}})
                 or (mode == "default" and item == {}))
    print(json.dumps({"value": "new" if different and after else "old"}))
"""


def discover(mode, *args, code=0):
    programs = [root / "before", root / "after"]
    for path in programs:
        path.write_text(f"#!/usr/bin/env python3\nmode = {mode!r}\n" + PROGRAM)
        path.chmod(0o700)
    result = subprocess.run(
        [binary, "discover", *programs, "--json", *args], cwd=root,
        env={"PATH": os.environ["PATH"], "HOME": str(root)}, timeout=120,
        capture_output=True, text=True,
    )
    assert result.returncode == code, (mode, result.returncode, result.stderr, result.stdout[:300])
    if code == 3:
        return
    report = json.loads(result.stdout)
    assert report["changed"] == len(report["differences"])
    assert report["compared"] == report["changed"] + report["unchanged"]
    assert isinstance(report["proposals"], list)
    if code == 0:
        assert report["unresolved"] == []
    return report


def proposal(report, example):
    assert report["changed"] == 1, report
    difference, = report["differences"]
    suggestion, = report["proposals"]
    for entry in (difference, suggestion):
        assert entry["input"] == example, entry
        assert entry["before"] == {"value": "old"}, entry
        assert entry["after"] == {"value": "new"}, entry
    assert isinstance(suggestion["question"], str) and suggestion["question"].strip()
    assert not suggestion.get("approved"), suggestion


def seed():
    options = {"text": "hello", "tags": ["a"]}
    original = {"name": "Ada", "options": options}
    (root / "example.json").write_text(json.dumps(original))
    contract = root / ".verdict/contract.toml"
    contract.parent.mkdir()
    contract.write_text("# Keep the existing project contract unchanged.\n")
    prior = contract.read_bytes()
    report = discover("seed", "--seed", "example.json", "--", "--label", "two words")
    proposal(report, {"options": options})
    for side in ("before", "after"):
        seen = [json.loads(line) for line in (root / f"{side}.jsonl").read_text().splitlines()]
        assert original in seen
        for nested in ({"tags": ["a"]}, {**options, "text": None},
                       {**options, "text": ""}, {**options, "tags": []}):
            assert {**original, "options": nested} in seen, (side, nested)
    assert contract.read_bytes() == prior
    assert [p for p in contract.parent.rglob("*") if p.is_file()] == [contract]


def default():
    proposal(discover("default"), {})
    assert not (root / ".verdict").exists()


def stability():
    report = discover("unstable", code=2)
    assert any(row["input"] == {} for row in report["unresolved"]), report
    assert report["differences"] == report["proposals"] == []
    report = discover("same")
    assert report["unchanged"] > 0
    assert report["differences"] == report["proposals"] == []


def errors():
    (root / "bad.json").write_text('{"bad":')
    discover("same", "--seed", "bad.json", code=3)
    (root / "after.jsonl").unlink(missing_ok=True)
    discover("error", code=3)
    log = root / "after.jsonl"
    assert log.exists() and log.stat().st_size > 0, "the failing program never ran"


binary = Path(sys.argv[1]).resolve()
scenario = sys.argv[2]
with tempfile.TemporaryDirectory() as folder:
    root = Path(folder).resolve()
    {"seed": seed, "default": default, "stability": stability, "errors": errors}[scenario]()
    print(f"PASS {scenario}")
