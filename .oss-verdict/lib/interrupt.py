"""interrupt.py OUT ERR BEATS -- CMD...: Ctrl-C a run.

Starts CMD, the CLI under test, with stdout in OUT, stderr in ERR, and SIGINT
at its default, as a terminal's foreground program has it. Once a heartbeat
file (beat-*) in the folder BEATS has grown, it waits 1 s more and sends
SIGINT to CMD's process alone. In a terminal Ctrl-C reaches the CLI's
process group, which the checks are not in, since each has a session of
its own. Then it watches the heartbeats from 2 s to 3 s after SIGINT.

Prints one line each:
  beating N             how many heartbeat files grew in the second before SIGINT
  exit RC SECS          CMD's exit status, and how long after SIGINT it ended; RC is
                        "none" if it was still running 10 s after SIGINT (it is then
                        killed) and "signal N" if a signal ended it
  stopped yes|no NAMES  whether no heartbeat file grew from 2 s to 3 s after SIGINT;
                        NAMES are the ones that grew
"""
import glob
import os
import signal
import subprocess
import sys
import time

out_path, err_path, beats = sys.argv[1:4]
cmd = sys.argv[5:] if sys.argv[4:5] == ["--"] else sys.argv[4:]


def sizes():
    return {os.path.basename(f): os.path.getsize(f) for f in glob.glob(os.path.join(beats, "beat-*"))}


with open(out_path, "wb") as out, open(err_path, "wb") as err:
    p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=out, stderr=err,
                         preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_DFL))
    start = time.monotonic()
    while not any(sizes().values()) and p.poll() is None and time.monotonic() - start < 30:
        time.sleep(0.05)
    before = sizes()
    time.sleep(1)
    after = sizes()
    print("beating", sum(1 for k, v in after.items() if v > before.get(k, 0)))
    sent = time.monotonic()
    if p.poll() is None:
        os.kill(p.pid, signal.SIGINT)
    ended = None
    s2 = None
    while time.monotonic() - sent < 3:
        if ended is None and p.poll() is not None:
            ended = time.monotonic() - sent
        if s2 is None and time.monotonic() - sent >= 2:
            s2 = sizes()
        time.sleep(0.02)
    s3 = sizes()
    if ended is None:
        try:
            p.wait(timeout=7)
            ended = time.monotonic() - sent
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
    rc = p.returncode
    if ended is None:
        print("exit none 10.00")
    elif rc < 0:
        print("exit signal %d %.2f" % (-rc, ended))
    else:
        print("exit %d %.2f" % (rc, ended))
    grew = sorted(k for k, v in s3.items() if v != (s2 or {}).get(k, 0))
    print("stopped", "no" if grew else "yes", " ".join(grew))
