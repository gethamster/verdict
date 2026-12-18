"""speed.py REF NEW DIR: the timing of speed.sh and speed-crlf.sh.

Runs `run --store memory -q DIR` with REF (the earlier release build) and
then NEW (this one) once untimed, then once each timed. Prints both wall
times. Exits 127 when REF does not complete a run, and 1, after a FAIL
line, when NEW does not or takes more than 3 times as long as REF plus
0.3 s.
"""
import subprocess
import sys
import time

ref, new, proj = sys.argv[1:4]


def timed(binary):
    t = time.monotonic()
    rc = subprocess.run([binary, "run", "--store", "memory", "-q", proj],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode
    return time.monotonic() - t if rc == 0 else None


times = []
for _ in range(2):
    r = timed(ref)
    if r is None:
        print("could not run: the earlier build did not complete a run")
        sys.exit(127)
    n = timed(new)
    if n is None:
        print("FAIL: this build did not complete a run")
        sys.exit(1)
    times = [r, n]
r, n = times
print("earlier build %.2fs, this build %.2fs" % (r, n))
if n > 3 * r + 0.3:
    print("FAIL: more than 3x slower than the earlier build")
    sys.exit(1)
