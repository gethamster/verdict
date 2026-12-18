#!/bin/sh
# build.sh PLATFORM (linux/amd64 or linux/arm64): the release build for that
# platform, run as the release service runs it (platform, source and a
# variables object), returns
#  - oss-verdict, oss-verdict-server and LICENSE,
#  - verdict-linux-<arch>.tar.gz holding exactly bin/oss-verdict,
#    bin/oss-verdict-server and LICENSE (and the folder bin/), each with the
#    bytes of the file beside the archive, owner 0 and time 0,
#  - both binaries as ELF executables for that platform's processor,
# and nothing else. The build itself runs both binaries on the platform
# before it returns, so a build that returns ran them.
set -eu
PLATFORM=$1
cd "$(dirname "$0")/../../.."
OUT=$(mktemp -d "${TMPDIR:-/tmp}/oss-verdict-release-XXXXXX")
trap 'rm -rf "$OUT"' EXIT
dagger call --progress=plain build --platform "$PLATFORM" --variables '{"RELEASE_PROBE":"1"}' \
  export --path "$OUT/out" >"$OUT/log" 2>&1 \
  || { tail -40 "$OUT/log"; echo "FAIL: the build for $PLATFORM failed"; exit 1; }
python3 -I - "$PLATFORM" "$OUT/out" <<'PY'
import hashlib, os, struct, sys, tarfile
platform, out = sys.argv[1:3]
arch = platform.split("/")[1]
archive = f"verdict-linux-{arch}.tar.gz"
machine = {"amd64": 62, "arm64": 183}[arch]
bad = []
want = sorted(["oss-verdict", "oss-verdict-server", "LICENSE", archive])
got = sorted(os.listdir(out))
print("output:", got)
if got != want:
    bad.append(f"the build returned {got}, not {want}")
sha = lambda data: hashlib.sha256(data).hexdigest()
raw = {}
for name in ("oss-verdict", "oss-verdict-server", "LICENSE"):
    path = os.path.join(out, name)
    if os.path.isfile(path):
        raw[name] = open(path, "rb").read()
for name in ("oss-verdict", "oss-verdict-server"):
    data = raw.get(name, b"")
    elf = data[:4] == b"\x7fELF" and struct.unpack_from("<H", data, 18)[0] == machine
    print(f"{name}: {len(data)} bytes, ELF for {arch}: {elf}")
    if not elf:
        bad.append(f"{name} is not an ELF executable for {arch}")
members = {}
if os.path.isfile(os.path.join(out, archive)):
    with tarfile.open(os.path.join(out, archive)) as tar:
        for m in tar.getmembers():
            if m.uid or m.gid or m.mtime:
                bad.append(f"{m.name} in the archive has owner {m.uid}:{m.gid} and time {m.mtime}, not 0")
            if m.isfile():
                members[m.name] = tar.extractfile(m).read()
            elif not (m.isdir() and m.name == "bin"):
                bad.append(f"the archive holds {m.name}, which is neither a file nor bin/")
print("archive:", sorted(members))
expect = {"bin/oss-verdict": "oss-verdict", "bin/oss-verdict-server": "oss-verdict-server", "LICENSE": "LICENSE"}
if sorted(members) != sorted(expect):
    bad.append(f"the archive holds {sorted(members)}, not {sorted(expect)}")
for member, name in expect.items():
    if member in members and name in raw and sha(members[member]) != sha(raw[name]):
        bad.append(f"{member} in the archive differs from {name} beside it")
for b in bad:
    print("FAIL: " + b)
if bad:
    sys.exit(1)
print("PASS")
PY
