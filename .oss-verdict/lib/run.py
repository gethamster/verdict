"""run.py [--lock NAME] [--limit SECS] [--out FILE] [--err FILE] [--time FILE] -- CMD...

Run CMD with an empty stdin and exit with its status: 124 when it outlives
--limit (it is sent SIGTERM, then SIGKILL 5 s later), 128+N when signal N
ends it. --out and --err send its output to files (else it is inherited), and
--time writes how long it ran, in seconds.

With --lock NAME it first takes the lock NAME and holds it while CMD runs.
The locks are files in one folder, oss-verdict-scenarios-locks under
$TMPDIR (else /tmp), shared by the scenarios of every contract. Three are
used: `docker`, held by every script that sizes Linux containers, so that
only one scenario at a time uses the Docker VM's memory; `timing`, held by
the runs whose concurrency or time is judged, so they never overlap; and
`build`, held while an earlier commit is built into the scenarios' cache.
Time spent waiting for a lock is not counted, and the lock is never passed
to CMD.
"""
import argparse
import fcntl
import os
import subprocess
import sys
import time

ap = argparse.ArgumentParser()
ap.add_argument("--lock", choices=["build", "docker", "timing"])
ap.add_argument("--limit", type=float)
ap.add_argument("--out")
ap.add_argument("--err")
ap.add_argument("--time")
ap.add_argument("cmd", nargs=argparse.REMAINDER)
a = ap.parse_args()
cmd = a.cmd[1:] if a.cmd[:1] == ["--"] else a.cmd
if not cmd:
    sys.exit("run.py: no command")

lock = None
if a.lock:
    locks = os.path.join(os.environ.get("TMPDIR") or "/tmp", "oss-verdict-scenarios-locks")
    os.makedirs(locks, exist_ok=True)
    lock = open(os.path.join(locks, a.lock + ".lock"), "a")
    fcntl.flock(lock, fcntl.LOCK_EX)

out = open(a.out, "wb") if a.out else None
err = open(a.err, "wb") if a.err else None
start = time.monotonic()
p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=out, stderr=err)
try:
    rc = p.wait(timeout=a.limit)
except subprocess.TimeoutExpired:
    p.terminate()
    try:
        p.wait(timeout=5)
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()
    rc = 124
secs = time.monotonic() - start
if a.time:
    with open(a.time, "w") as f:
        f.write("%.2f\n" % secs)
sys.exit(rc if rc >= 0 else 128 - rc)
