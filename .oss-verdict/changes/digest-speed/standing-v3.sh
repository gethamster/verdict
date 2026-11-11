#!/bin/sh
# The repository's own contract opts in to parallel: .oss-verdict/contract.toml,
# read as TOML, has version 3 and parallel = true, and is otherwise exactly
# its version 2 (standing-v2.toml beside this script, the file as it was at
# b9f2d9c): the same project, thread, checks and obligations, field for
# field. A file comment may change.
set -eu
cd "$(dirname "$0")/../../.."
python3 -I - .oss-verdict/changes/digest-speed/standing-v2.toml .oss-verdict/contract.toml <<'PY'
import sys, tomllib
old = tomllib.load(open(sys.argv[1], "rb"))
try:
    new = tomllib.load(open(sys.argv[2], "rb"))
except Exception as e:  # noqa: BLE001
    print(f"FAIL: .oss-verdict/contract.toml does not parse: {e!r}")
    sys.exit(1)
bad = []
print(f"version {new.get('version')!r}, parallel {new.get('parallel')!r}")
if new.get("version") != 3:
    bad.append(f"version is {new.get('version')!r}, want 3")
if new.get("parallel") is not True:
    bad.append(f"parallel is {new.get('parallel')!r}, want true")
rest_new = {k: v for k, v in new.items() if k not in ("version", "parallel")}
rest_old = {k: v for k, v in old.items() if k not in ("version", "parallel")}
if rest_new != rest_old:
    keys = sorted(k for k in set(rest_new) | set(rest_old) if rest_new.get(k) != rest_old.get(k))
    bad.append(f"other than version and parallel, it differs from version 2 in: {keys}")
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
