"""Check the comparison and review views with two local copies of a project."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib

CONTRACT = """
project = "sample"
thread = "local"
version = 1

[[check]]
id = "palette"
run = "sh tests/check.sh"
files = ["tests/check.sh", "tests/color.txt"]

[[obligation]]
id = "recognized"
claim = "The example color is recognized."
falsifier = "The example color is unknown."
limitations = "Only the sample palette was tested."
check = "palette"

[[obligation]]
id = "lowercase"
claim = "The example color uses lowercase."
falsifier = "An uppercase letter occurs."
limitations = "Only ASCII was tested."
check = "palette"
"""


def cli(*args, cwd, code=0):
    result = subprocess.run(
        [binary, *args], cwd=cwd, capture_output=True, text=True, timeout=30,
        env={"HOME": str(root), "PATH": os.environ["PATH"],
             "GIT_CEILING_DIRECTORIES": str(root)},
    )
    assert result.returncode == code, (args, result.returncode, result.stdout, result.stderr)
    return result.stdout


def project(name):
    path = root / name
    (path / "tests").mkdir(parents=True)
    (path / "tests/check.sh").write_text("echo ran >> ../calls\ngrep -qx green tests/color.txt\n")
    (path / "tests/color.txt").write_bytes(b"green\n")
    return path


def compare():
    old, new = project("previous tree"), project("current tree")
    # The contract files themselves do not live in either project.
    docs = root / "versions"
    docs.mkdir()
    (docs / "old.toml").write_text(CONTRACT)
    candidate = docs / "new.toml"
    candidate.write_text(CONTRACT)
    args = ("extends", "old.toml", "new.toml")
    roots = ("--roots", old, new)

    def report(*options, code=0):
        return json.loads(cli(*args, *options, "--json", cwd=docs, code=code))

    same = report(*roots)
    assert same["extends"] is True and same["same"] is True, same
    target = new / "tests/color.txt"
    target.write_bytes(b"amber\n")  # Same length, same file name, same contract.
    structural = report()
    assert structural["extends"] is True and structural["same"] is True, structural
    for version in (1, 2):
        candidate.write_text(CONTRACT.replace("version = 1", f"version = {version}"))
        changed = report(*roots, code=1)
        assert changed["extends"] is False and changed["same"] is False, changed
        assert any("palette" in str(reason) and "tests/color.txt" in str(reason)
                   for reason in changed["reasons"]), changed
    text = cli(*args, *roots, cwd=docs, code=1)
    assert "palette" in text and "tests/color.txt" in text, text
    target.unlink()
    cli(*args, *roots, cwd=docs, code=3)
    target.write_bytes(b"green\n")
    previous = old / "tests/color.txt"
    previous.unlink()
    previous.mkdir()  # Cannot be read as a file, even by a privileged user.
    cli(*args, *roots, cwd=docs, code=3)
    assert not (root / "calls").exists(), "comparison ran a check"


def status():
    path = project("project")
    (path / ".verdict").mkdir()
    (path / ".verdict/contract.toml").write_text(CONTRACT)
    options = ("--store", f"sqlite://{root / 'sample.db'}", "--contract", ".verdict/contract.toml")
    cli("freeze", *options, cwd=path)
    cli("run", *options, cwd=path)
    report = json.loads(cli("status", *options, "--json", cwd=path))
    full = cli("status", *options, "--format", "full", cwd=path)
    assert report["verdict"] == "passed", report
    for obligation in tomllib.loads(CONTRACT)["obligation"]:
        row, = [r for r in report["obligations"] if r["id"] == obligation["id"]]
        assert row["status"] == "passed", row
        for field in ("falsifier", "limitations"):
            assert row.get(field) == obligation[field], (field, row)
        assert obligation["limitations"] in " ".join(full.split()), full


binary = Path(sys.argv[1]).resolve()
scenario = sys.argv[2]
with tempfile.TemporaryDirectory() as folder:
    root = Path(folder).resolve()
    {"compare": compare, "status": status}[scenario]()
    print(f"PASS {scenario}")
