"""stamp.py [--lock] [--limit SECS] --out FILE --err FILE --log FILE [--markers DIR] -- CMD...

Run CMD (the CLI under test) as run.py does, with an empty stdin and its
stdout in --out, and note when things happen while it runs:
- each line of its stderr, with the time it arrived (stderr is a pipe, not a
  terminal, as it is in CI). The bytes also go to --err
  as they came;
- each file that appears in the folder --markers (the scenario's checks
  touch `<id>.start` as their first act and `<id>.end` as their last), with
  the time it was first seen. The folder is looked at every 5 ms.

Times are seconds since CMD was started. --log gets one JSON object:
  {"exit": RC, "secs": S, "lines": [[T, TEXT], ...], "tail": TEXT or null,
   "events": {"<id>.start": T, ...}}
TEXT is a line decoded as UTF-8 (bad bytes replaced), without its "\n";
"tail" is what came after the last "\n", if anything.

Exits with CMD's status: 124 when it outlives --limit (it is sent SIGTERM,
then SIGKILL 5 s later), 128+N when signal N ends it. --lock takes the
scenarios' `timing` lock first, the one `run.py --lock timing` takes (see
../../lib/run.py); time spent waiting for it is not counted.
"""
import argparse
import fcntl
import json
import os
import subprocess
import sys
import threading
import time

ap = argparse.ArgumentParser()
ap.add_argument("--lock", action="store_true")
ap.add_argument("--limit", type=float, default=300)
ap.add_argument("--out", required=True)
ap.add_argument("--err", required=True)
ap.add_argument("--log", required=True)
ap.add_argument("--markers")
ap.add_argument("cmd", nargs=argparse.REMAINDER)
a = ap.parse_args()
cmd = a.cmd[1:] if a.cmd[:1] == ["--"] else a.cmd
if not cmd:
    sys.exit("stamp.py: no command")

lock = None
if a.lock:
    locks = os.path.join(os.environ.get("TMPDIR") or "/tmp", "oss-verdict-scenarios-locks")
    os.makedirs(locks, exist_ok=True)
    lock = open(os.path.join(locks, "timing.lock"), "a")
    fcntl.flock(lock, fcntl.LOCK_EX)

lines = []
tail = bytearray()
events = {}


def look(now):
    if not a.markers:
        return
    try:
        names = os.listdir(a.markers)
    except OSError:
        return
    for n in names:
        if n not in events:
            events[n] = now


out = open(a.out, "wb")
err = open(a.err, "wb")
start = time.monotonic()
p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.PIPE)


def read():
    fd = p.stderr.fileno()
    while True:
        chunk = os.read(fd, 65536)
        if not chunk:
            break
        now = time.monotonic() - start
        err.write(chunk)
        err.flush()
        tail.extend(chunk)
        while True:
            i = tail.find(b"\n")
            if i < 0:
                break
            lines.append([round(now, 3), tail[:i].decode("utf-8", "replace")])
            del tail[: i + 1]


reader = threading.Thread(target=read, daemon=True)
reader.start()
rc = None
while rc is None:
    now = time.monotonic() - start
    look(now)
    rc = p.poll()
    if rc is None and now > a.limit:
        p.terminate()
        try:
            p.wait(timeout=5)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
        rc = 124
        break
    time.sleep(0.005)
secs = time.monotonic() - start
look(secs)
reader.join(timeout=10)
err.close()
out.close()
if rc != 124 and rc < 0:
    rc = 128 - rc
with open(a.log, "w") as f:
    json.dump({"exit": rc, "secs": round(secs, 3), "lines": lines,
               "tail": tail.decode("utf-8", "replace") if tail else None,
               "events": {k: round(v, 3) for k, v in events.items()}}, f, indent=1)
sys.exit(rc)
