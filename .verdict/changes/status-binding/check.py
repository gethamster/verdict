"""Check revision and local file bindings on saved passes."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

binary = Path(sys.argv[1]).resolve()
head = "a" * 40
other = "b" * 40
digest = "sha256:" + "0123456789abcdef" * 4
pair = {"commit": head, "current_commit": head}
local = {"commit": None, "current_commit": head, "artifact_digest": digest}
errors = []


def check(name, identity, *, valid=False, change_head=None):
    saved = {
        "scope": "thread", "verdict": "passed", "summary": "The required check passed.",
        "counts": {"passed": 1, "failed": 1, "fixing": 0, "needs_evidence": 0,
                   "running": 0, "not_run": 0},
        "obligations": [
            {"id": "test", "name": "Test", "status": "passed", "result": "accept"},
            {"id": "extra", "name": "Extra", "status": "failed", "result": "reject",
             "mandatory": False},
        ],
        "screenshots": [], "actions": [],
        "run": {"out_of_date": False, **identity},
    }
    if change_head is not None:
        saved = {"sourceChange": {"headSha": change_head, "verdict": saved}}
    result = subprocess.run(
        [binary, "status", "--input", "-", "--json"], input=json.dumps(saved),
        text=True, capture_output=True, timeout=30, cwd=root,
        env={"HOME": root, "PATH": os.environ["PATH"], "GIT_CEILING_DIRECTORIES": root},
    )
    verdict = json.loads(result.stdout).get("verdict") if result.stdout.strip() else None
    if valid:
        ok = result.returncode == 0 and verdict == "passed"
    else:
        ok = result.returncode == 3 and (
            verdict == "error" or (not result.stdout.strip() and result.stderr.strip())
        )
    if not ok:
        errors.append(f"{name}: exit {result.returncode}, verdict {verdict} {result.stderr.strip()}".rstrip())


with tempfile.TemporaryDirectory() as root:
    check("matching commits", pair, valid=True)
    check("saved local files", {"artifact_digest": digest}, valid=True)
    check("saved local files with HEAD", local, valid=True)
    check("missing identity", {})
    check("blank commits", {"commit": "  ", "current_commit": "  "})
    check("only checked commit", {"commit": head})
    check("only current commit", {"current_commit": head})
    for bad in (" ", digest[7:], digest[:-1], digest + "0", digest[:-1] + "z"):
        check(f"invalid digest {bad!r}", {"artifact_digest": bad})
    check("conflicting commits", {**local, "commit": other})
    check("matching source change", pair, change_head=head, valid=True)
    check("different source change", pair, change_head=other)
    check("local files cannot identify a source change", local, change_head=head)
    incomplete = {"commit": head, "artifact_digest": digest}
    check("source change missing current commit", incomplete, change_head=head)

if errors:
    raise SystemExit("\n".join(errors))
print("PASS binding")
