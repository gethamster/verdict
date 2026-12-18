"""normalize.py FILE: print what `oss-verdict run` printed on stdout (FILE),
with what differs from run to run replaced (stdout-unchanged.sh):
- the times: "issued_at", "collected_at" and "frozen_at" in JSON, and the
  checks' durations (`"duration_ms": N` in JSON, `N ms` in Markdown);
- the attempt id (`att-` and 24 hex digits), which the runner id names too;
- the scenario repository's commit (`"commit"` in in-toto), which git makes
  from the time of the commit.
Everything else, the layout and every other byte included, is left as it is.
"""
import re
import sys

text = open(sys.argv[1], encoding="utf-8", errors="replace").read()
text = re.sub(r'"(issued_at|collected_at|frozen_at)": "[^"]*"', r'"\1": "<time>"', text)
text = re.sub(r'"duration_ms": \d+', '"duration_ms": <ms>', text)
text = re.sub(r"\b\d+ ms\b", "<ms> ms", text)
text = re.sub(r"att-[0-9a-f]{24}", "att-<attempt>", text)
text = re.sub(r'"commit": "[0-9a-f]{40}"', '"commit": "<commit>"', text)
sys.stdout.write(text)
