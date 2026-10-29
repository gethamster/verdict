#!/usr/bin/env bash
# Rename a temp copy and assert nothing stale remains and the workspace builds.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/repo" && tar -C "$root" --exclude=./target --exclude=./.git -cf - . | tar -C "$tmp/repo" -xf -
old="$(cat "$root/.service-name")"; new="oss-renametest"
"$tmp/repo/scripts/rename.sh" "$new" >/dev/null
cd "$tmp/repo"
s="${old//-/_}"; u="$(tr '[:lower:]' '[:upper:]' <<<"$s")"
stale="$(grep -rIlE "$old|$s|$u" . | xargs -r grep -LE 'rename:keep' || true)"
stale_lines="$(grep -rInE "$old|$s|$u" . | grep -v 'rename:keep' || true)"
[[ -z "$stale_lines" ]] || { echo "FAIL stale references:"; echo "$stale_lines"; exit 1; }
[[ -z "$(find . -name "*$old*" -o -name "*$s*")" ]] || { echo "FAIL stale paths"; exit 1; }
[[ -d "crates/$new-schema" && "$(cat .service-name)" == "$new" ]] || { echo "FAIL dirs"; exit 1; }
CARGO_TARGET_DIR="${RENAME_TEST_TARGET:-$tmp/target}" cargo test -q --offline 2>&1 | grep -E 'test result' | grep -v ' 0 passed; 0 failed; 0 ignored' || true
CARGO_TARGET_DIR="${RENAME_TEST_TARGET:-$tmp/target}" cargo test -q --offline >/dev/null 2>&1 || { echo "FAIL cargo test in renamed copy"; exit 1; }
echo "PASS rename test ($old -> $new)"
