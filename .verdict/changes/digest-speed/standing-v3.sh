#!/bin/sh
# Preserve all checks and obligations from version 2, parallel execution
# from version 3 and the repository contract gate added in version 4.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - .verdict/changes/digest-speed/standing-v2.toml .verdict/contract.toml <<'PY'
import sys, tomllib
old = tomllib.load(open(sys.argv[1], "rb"))
try:
    new = tomllib.load(open(sys.argv[2], "rb"))
except Exception as e:  # noqa: BLE001
    print(f"FAIL: .verdict/contract.toml does not parse: {e!r}")
    sys.exit(1)
bad = []
print(f"version {new.get('version')!r}, parallel {new.get('parallel')!r}")
if new.get("version") != 4:
    bad.append(f"version is {new.get('version')!r}, want 4")
if new.get("parallel") is not True:
    bad.append(f"parallel is {new.get('parallel')!r}, want true")
old["check"].append({
    "id": "contracts", "run": "dagger call contracts",
    "expect": "contracts: ok", "timeout_secs": 1800,
})
old["obligation"].append({
    "id": "contracts",
    "claim": "Every repository contract validates and freezes with its listed files in a disposable store without running any contract commands.",
    "falsifier": "A malformed contract or a missing pinned file passes, a contract is skipped, or a check command runs during verification.",
    "check": "contracts",
})
rest_new = {k: v for k, v in new.items() if k not in ("version", "parallel")}
rest_old = {k: v for k, v in old.items() if k not in ("version", "parallel")}
if rest_new != rest_old:
    keys = sorted(k for k in set(rest_new) | set(rest_old) if rest_new.get(k) != rest_old.get(k))
    bad.append(f"unexpected changes to the standing contract in: {keys}")
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
