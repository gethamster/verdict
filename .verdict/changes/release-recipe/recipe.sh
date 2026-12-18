#!/bin/sh
# The recipe the release service reads is whole, read without building:
#  - release.json: schema_version 1, module ".", build "build", checks
#    {"test": "test"}, variables_argument "variables", and source_paths that
#    all exist and name the manifests, crates/, LICENSE, .dagger, dagger.json
#    and release.json itself;
#  - the module's `build` and `test` functions each take `platform`, `source`
#    and `variables`;
#  - every image the module's build starts from is named by digest: no
#    `from_(` in the module takes a literal or an f-string, and RUST and
#    SMOKE end in @sha256: and 64 hex digits;
#  - RUST_CHANNEL is rust-toolchain.toml's channel.
# Then, asking Dagger (nothing compiles; the build refuses first):
#  - a variable that names a setting the recipe owns is refused, by name;
#  - variables that are not an object of strings are refused;
#  - a platform the build does not know is refused.
set -eu
cd "$(dirname "$0")/../../.."
OUT=$(mktemp -d "${TMPDIR:-/tmp}/oss-verdict-recipe-XXXXXX")
trap 'rm -rf "$OUT"' EXIT
refused() { # refused LABEL TEXT ARGS...: the build fails, saying TEXT
  label=$1 text=$2; shift 2
  if dagger call --progress=plain build "$@" export --path "$OUT/$label" >"$OUT/$label.log" 2>&1; then
    echo "FAIL: $label: the build ran"; return 1
  fi
  grep -q "$text" "$OUT/$label.log" || { tail -15 "$OUT/$label.log"; echo "FAIL: $label: the build failed without saying '$text'"; return 1; }
  echo "$label: refused"
}
FAILED=0
refused reserved "CARGO_TARGET_DIR conflicts" --platform linux/amd64 --variables '{"CARGO_TARGET_DIR":"/elsewhere"}' || FAILED=1
refused toolchain "RUSTUP_TOOLCHAIN conflicts" --platform linux/arm64 --variables '{"RUSTUP_TOOLCHAIN":"nightly"}' || FAILED=1
refused shape "JSON object of strings" --platform linux/amd64 --variables '{"JOBS":4}' || FAILED=1
refused platform "Unsupported release platform" --platform darwin/arm64 || FAILED=1
python3 -I - <<'PY' || FAILED=1
import ast, json, os, re, sys, tomllib
bad = []
recipe = json.load(open("release.json"))
for key, want in [("schema_version", 1), ("module", "."), ("build", "build"), ("checks", {"test": "test"}), ("variables_argument", "variables")]:
    print(f"release.json {key}: {recipe.get(key)!r}")
    if recipe.get(key) != want:
        bad.append(f"release.json: {key} is {recipe.get(key)!r}, not {want!r}")
paths = recipe.get("source_paths") or []
for need in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates", "LICENSE", ".dagger", "dagger.json", "release.json"]:
    if need not in paths:
        bad.append(f"release.json: source_paths lacks {need}")
for path in paths:
    if not os.path.exists(path):
        bad.append(f"release.json: source_paths names {path}, which does not exist")
source = open(".dagger/src/verdict_release/main.py").read()
tree = ast.parse(source)
consts = {}
for node in tree.body:
    if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name):
        try:
            consts[node.targets[0].id] = ast.literal_eval(node.value)
        except ValueError:
            pass
channel = consts.get("RUST_CHANNEL")
pinned = tomllib.load(open("rust-toolchain.toml", "rb"))["toolchain"]["channel"]
print(f"RUST_CHANNEL: {channel!r}; rust-toolchain.toml: {pinned!r}")
if channel != pinned:
    bad.append(f"RUST_CHANNEL is {channel!r} but rust-toolchain.toml pins {pinned!r}")
digest = re.compile(r"@sha256:[0-9a-f]{64}\b")
for name in ("RUST", "SMOKE"):
    line = next((l for l in source.splitlines() if l.startswith(name + " = ")), "")
    print(line[:110])
    if not digest.search(line):
        bad.append(f"{name} is not an image named by digest")
if f"rust:{channel}-bookworm@sha256:" not in source.replace("{RUST_CHANNEL}", str(channel)):
    bad.append("RUST is not the rust image of RUST_CHANNEL")
functions = {}
for node in ast.walk(tree):
    if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
        functions[node.name] = [a.arg for a in node.args.args]
    if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute) and node.func.attr == "from_":
        arg = node.args[0]
        # The services the tests talk to are images of the local stack, not
        # part of a release build.
        if not (isinstance(arg, ast.Name) and arg.id in {"RUST", "SMOKE", "POSTGRES_IMAGE", "CLICKHOUSE_IMAGE", "COLLECTOR_IMAGE", "i"}):
            bad.append(f"line {node.lineno}: from_() takes {ast.unparse(arg)}, not an image constant")
for name in ("build", "test"):
    args = functions.get(name, [])
    print(f"{name}{tuple(args)}")
    for need in ("platform", "source", "variables"):
        if need not in args:
            bad.append(f"{name} does not take {need}")
for b in bad:
    print("FAIL: " + b)
sys.exit(1 if bad else 0)
PY
if [ "$FAILED" = 0 ]; then echo "PASS"; else exit 1; fi
