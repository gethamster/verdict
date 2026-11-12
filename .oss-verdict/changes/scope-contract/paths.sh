#!/bin/sh
# A document is found as a TOML contract file is. On one SQLite store.
# Repository r: file a, the standing contract (check `true`), and
# docs/scope.md, a document whose contract (thread scope) has the check
# `true`; all committed. Outside r: out.md, the same document for thread
# out.
#  - `freeze --contract out.md r` and `run -q --contract out.md r`: exit 0
#    (a contract file may live outside the project).
#  - In r, `freeze --contract docs/scope.md` and `run -q` with it: exit 0.
#  - In r, `show --commit HEAD --contract docs/scope.md`: exit 0. Then the
#    work tree's docs/scope.md loses its block (not committed): the same
#    show still exits 0 (the document is the commit's), while
#    `show --contract docs/scope.md` exits 3.
#  - `show --commit HEAD --contract <absolute path of docs/scope.md>`:
#    exit 3, and stderr says "inside the commit".
#  - `freeze --contract no-such.md`: exit 3, and stderr names the file.
#  - `freeze --all --contract docs/scope.md`: exit 3.
#  - Repository q: a standing contract and .oss-verdict/changes/c/contract.md
#    (a document with a contract) but no contract.toml there:
#    `freeze --all` exits 3 and stderr names the folder.
. "$(dirname "$0")/../../lib/lib.sh"
ST="sqlite://$W/s.db"
# doc FILE THREAD: a document whose contract, for THREAD, has the check `true`.
doc() {
  mkdir -p "$(dirname "$1")"
  check a true | mk "$W" tmp.toml "$2"
  { printf '# Scope\n\n```toml oss-verdict-contract\n'; cat "$W/tmp.toml"; printf '```\n'; } > "$1"
}
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; simple "$P"; doc "$P/docs/scope.md" scope; commit "$P"
doc "$W/out.md" out

cli o1 "$OV" freeze --store "$ST" --contract "$W/out.md" "$P"; want o1 0
cli o2 "$OV" run -q --store "$ST" --contract "$W/out.md" "$P"; want o2 0

cd "$P"
cli i1 "$OV" freeze --store "$ST" --contract docs/scope.md; want i1 0
cli i2 "$OV" run -q --store "$ST" --contract docs/scope.md; want i2 0
cli c1 "$OV" show --store "$ST" --commit HEAD --contract docs/scope.md; want c1 0
printf '# Scope\n\nNo block.\n' > docs/scope.md
cli c2 "$OV" show --store "$ST" --commit HEAD --contract docs/scope.md; want c2 0
cli c3 "$OV" show --store "$ST" --contract docs/scope.md; want c3 3
cli c4 "$OV" show --store "$ST" --commit HEAD --contract "$P/docs/scope.md"; want c4 3
grep -q 'inside the commit' "$W/c4.err" || fail "c4: stderr does not say the path must be inside the commit: $(cerr c4)"
cli m1 "$OV" freeze --store "$ST" --contract no-such.md; want m1 3
grep -q 'no-such.md' "$W/m1.err" || fail "m1: stderr does not name no-such.md: $(cerr m1)"
git checkout -q -- docs/scope.md
cli a1 "$OV" freeze --store "$ST" --all --contract docs/scope.md; want a1 3
cd "$ROOT"

Q="$W/q"; mkdir -p "$Q"; echo a > "$Q/a"; simple "$Q" q; doc "$Q/.oss-verdict/changes/c/contract.md" c; commit "$Q"
cli q1 "$OV" freeze --store "$ST" --all "$Q"; want q1 3
grep -q 'changes/c' "$W/q1.err" || fail "q1: stderr does not name the folder: $(cerr q1)"
finish
