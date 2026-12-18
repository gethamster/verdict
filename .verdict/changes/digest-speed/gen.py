"""gen.py DIR FILES SIZE: write FILES files of SIZE bytes each under DIR, in
folders of 100, with content fixed by their path (the same on every run, and
no two alike)."""
import hashlib
import os
import sys

root, files, size = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
for i in range(files):
    d = os.path.join(root, "src", "d%04d" % (i // 100))
    if i % 100 == 0:
        os.makedirs(d, exist_ok=True)
    seed = hashlib.sha256(b"%d" % i).digest()
    block = (seed * (size // len(seed) + 1))[:size]
    with open(os.path.join(d, "f%05d.txt" % i), "wb") as f:
        f.write(block)
