#!/bin/sh
# `freeze` and `run` say which document the contract came from. Project r
# (one file, committed) and, outside it, scope.md: a document whose contract
# block holds a contract whose check is `true`. H is `shasum -a 256` of
# scope.md, and the line wanted is, alone on a line of stderr,
# `oss-verdict: contract source: <path as given> sha256:H`.
#  - `freeze --contract scope.md`: exit 0, the line once on stderr, and
#    stdout is one line ending in the contract's digest.
#  - `run`, `run --brief` and `run -q --format json`, each in an environment
#    of its own: exit 0, the line once on stderr, none on stdout, and the
#    last one's stdout is JSON.
#  - A sentence added to scope.md outside the block: `freeze` again exits 0
#    with the same contract digest, and the line now holds the new file's
#    hash, not H.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; commit "$P"
DOC="$W/scope.md"
{ printf '# Scope\n\nWhat is built.\n\n```toml oss-verdict-contract\n'
  check a true | mk "$W" x.toml main; cat "$W/x.toml"; printf '```\n'; } > "$DOC"
ST="sqlite://$W/s.db"
hash_of() { shasum -a 256 "$1" | cut -d' ' -f1; }
# sourced NAME HASH: NAME's stderr holds the line for HASH exactly once,
# and its stdout holds no such line.
sourced() {
  n=$(grep -cxF "oss-verdict: contract source: $DOC sha256:$2" "$W/$1.err" || true)
  [ "$n" = 1 ] || fail "$1: the line for $2 is on stderr $n times, want 1: $(cerr "$1")"
  n=$(grep -c "contract source" "$W/$1.err" || true)
  [ "$n" = 1 ] || fail "$1: stderr holds $n contract source lines, want 1"
  if grep -q "contract source" "$W/$1.out"; then fail "$1: the line is on stdout"; fi
}
H=$(hash_of "$DOC"); echo "document: sha256:$H"
[ ${#H} = 64 ] || { echo "FAIL: setup: no SHA-256 of the document: $H"; exit 1; }

cli f "$OV" freeze --store "$ST" --contract "$DOC" "$P"; want f 0; sourced f "$H"
[ "$(lines "$W/f.out")" = 1 ] || fail "f: stdout is not one line: $(cat "$W/f.out")"
D=$(frozen f)
cli r1 "$OV" run --store "$ST" --env e1 --contract "$DOC" "$P"; want r1 0; sourced r1 "$H"
cli r2 "$OV" run --brief --store "$ST" --env e2 --contract "$DOC" "$P"; want r2 0; sourced r2 "$H"
cli r3 "$OV" run -q --format json --store "$ST" --env e3 --contract "$DOC" "$P"; want r3 0; sourced r3 "$H"
[ "$(field "$W/r3.out" decision)" = accept ] || fail "r3: stdout is not the verdict's JSON: $(head -c 200 "$W/r3.out")"

printf '\nOne more sentence.\n' >> "$DOC"
H2=$(hash_of "$DOC")
[ "$H2" != "$H" ] || { echo "FAIL: setup: the document did not change"; exit 1; }
cli f2 "$OV" freeze --store "$ST" --contract "$DOC" "$P"; want f2 0; sourced f2 "$H2"
[ "$(frozen f2)" = "$D" ] || fail "f2: prose outside the block changed the digest: $(frozen f2), was $D"
finish
