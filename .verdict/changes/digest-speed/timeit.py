"""timeit.py REF NEW PROJECT W: the timings of faster.sh (see there); prints
one line per pair and a FAIL line per ratio over its limit, exits 1 if any."""
import os, statistics, subprocess, sys, time
ref, new, proj, w = sys.argv[1:5]
env_ref = dict(os.environ, HOME=os.path.join(w, "refhome"))
def timed(cmd, env, want):
    t = time.monotonic()
    rc = subprocess.run(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE).returncode
    took = time.monotonic() - t
    if rc != want:
        raise SystemExit(f"FAIL: {' '.join(cmd[:3])}...: exit {rc}, want {want}")
    return took
show_ref = [ref, "show", "--store", f"sqlite://{w}/m.db", proj]
show_new = [new, "show", "--store", f"sqlite://{w}/s.db", proj]
run_ref = [ref, "run", "-q", "--store", "memory", proj]
run_new = [new, "run", "-q", "--store", "memory", proj]
pairs = {
    "show, kept":      (show_ref, env_ref, 2, show_new, os.environ, 2, 0.5),
    "show --no-cache": (show_ref, env_ref, 2, show_new + ["--no-cache"], os.environ, 2, 1.25),
    "run --no-cache":  (run_ref, env_ref, 0, run_new + ["--no-cache"], os.environ, 0, 0.8),
    "run, kept":       (run_ref, env_ref, 0, run_new, os.environ, 0, 0.5),
}
bad = []
for name, (rc_, re_, rw, nc, ne, nw, limit) in pairs.items():
    timed(rc_, re_, rw); timed(nc, ne, nw)  # untimed first runs
    a, b = [], []
    for _ in range(5):
        a.append(timed(rc_, re_, rw))
        b.append(timed(nc, ne, nw))
    ma, mb = statistics.median(a), statistics.median(b)
    ratio = mb / ma
    print(f"{name}: main {ma:.3f}s, now {mb:.3f}s, ratio {ratio:.2f} (at most {limit})")
    if ratio > limit:
        bad.append(f"{name}: ratio {ratio:.2f}, want at most {limit}")
for b in bad:
    print("FAIL: " + b)
sys.exit(1 if bad else 0)
