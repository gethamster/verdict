#!/bin/sh
# New contracts from `oss-verdict init` opt in. For each kind of project init
# knows (a Rust crate, a Go module, a Python project, a Node package and a
# folder with none of them), `init` exits 0 and writes a contract whose
# top-level `parallel` is true (read as TOML), with a comment (a line starting
# with #) among the three lines above `parallel = true` that says what it
# promises: it mentions sharing (`share`, any case). `freeze` then exits 0.
. "$(dirname "$0")/../../lib/lib.sh"
mkdir -p "$W/rust" "$W/go" "$W/python" "$W/node" "$W/other"
printf '[package]\nname = "x"\nversion = "0.1.0"\nedition = "2021"\n' > "$W/rust/Cargo.toml"
printf 'module example.com/x\n\ngo 1.22\n' > "$W/go/go.mod"
printf '[project]\nname = "x"\nversion = "0.1.0"\n' > "$W/python/pyproject.toml"
printf '{"name": "x", "version": "0.1.0", "scripts": {"test": "true"}}\n' > "$W/node/package.json"
echo x > "$W/other/README"
for k in rust go python node other; do
  commit "$W/$k"
  cli "init-$k" "$OV" init "$W/$k"
  echo "$k: init exit $RC"
  [ "$RC" = 0 ] || { fail "$k: init: exit $RC $(cerr "init-$k")"; continue; }
  python3 -I - "$k" "$W/$k/.oss-verdict/contract.toml" <<'PY' || FAILED=1
import re, sys, tomllib
kind, path = sys.argv[1], sys.argv[2]
text = open(path).read()
bad = []
try:
    data = tomllib.loads(text)
except Exception as e:  # noqa: BLE001
    data = {}
    bad.append(f"{kind}: the contract is not TOML: {e!r}")
if data.get("parallel") is not True:
    bad.append(f"{kind}: top-level parallel is {data.get('parallel')!r}, want true")
lines = text.splitlines()
at = [i for i, l in enumerate(lines) if re.match(r"\s*parallel\s*=\s*true\b", l)]
above = lines[max(0, at[0] - 3):at[0]] if at else []
said = [l for l in above if l.lstrip().startswith("#") and re.search(r"share", l, re.I)]
print(f"{kind}: parallel {data.get('parallel')!r}; comment above: {said[:1]}")
if not said:
    bad.append(f"{kind}: no comment among the three lines above `parallel = true` mentions sharing")
for b in bad:
    print("FAIL: " + b)
sys.exit(1 if bad else 0)
PY
  git -C "$W/$k" add -A && git -C "$W/$k" commit -qm contract
  cli "freeze-$k" "$OV" freeze --store "sqlite://$W/$k.db" "$W/$k"
  [ "$RC" = 0 ] || fail "$k: freeze of the template: exit $RC $(cerr "freeze-$k")"
done
finish
