#!/bin/sh
# Each document gets its own contract source line, in the order given.
# Project r (one file, committed) and, outside it, a.md (thread a) and b.md
# (thread b), documents whose contracts have the check `true`, and c.toml
# (thread c), a TOML contract file with the same check. HA and HB are
# `shasum -a 256` of a.md and b.md. The lines wanted on stderr are
# `oss-verdict: contract source: <b.md as given> sha256:HB` and then the
# same for a.md and HA: exactly those two, in that order, and none for
# c.toml.
#  - `freeze` with `--contract` for b.md, c.toml and a.md, in that order:
#    exit 0, the two lines on stderr, none on stdout.
#  - `run`, `run --brief` and `run -q`, each in an environment of its own,
#    with the same three: exit 0, the two lines on stderr, none on stdout.
#  - `run -q` with a.md then b.md: the two lines the other way round.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; commit "$P"
for t in a b; do
  check a true | mk "$W" tmp.toml "$t"
  { printf '# %s\n\n```toml oss-verdict-contract\n' "$t"; cat "$W/tmp.toml"; printf '```\n\nThe end of %s.\n' "$t"; } > "$W/$t.md"
done
check a true | mk "$W" c.toml c
ST="sqlite://$W/s.db"
hash_of() { shasum -a 256 "$1" | cut -d' ' -f1; }
HA=$(hash_of "$W/a.md"); HB=$(hash_of "$W/b.md"); echo "a.md: sha256:$HA, b.md: sha256:$HB"
[ ${#HA} = 64 ] && [ ${#HB} = 64 ] && [ "$HA" != "$HB" ] || { echo "FAIL: setup: no two SHA-256 of the documents"; exit 1; }
LA="oss-verdict: contract source: $W/a.md sha256:$HA"
LB="oss-verdict: contract source: $W/b.md sha256:$HB"
# sourced NAME FIRST SECOND: NAME's stderr holds exactly the contract source
# lines FIRST then SECOND, and its stdout none.
sourced() {
  got=$(grep 'contract source' "$W/$1.err" || true)
  [ "$got" = "$2
$3" ] || fail "$1: the contract source lines on stderr are not the two wanted, in order: $(printf '%s' "$got" | tr '\n' '|') $(cerr "$1")"
  if grep -q "contract source" "$W/$1.out"; then fail "$1: a contract source line is on stdout"; fi
}
set -- --contract "$W/b.md" --contract "$W/c.toml" --contract "$W/a.md"
cli f "$OV" freeze --store "$ST" "$@" "$P"; want f 0; sourced f "$LB" "$LA"
cli r1 "$OV" run --store "$ST" --env e1 "$@" "$P"; want r1 0; sourced r1 "$LB" "$LA"
cli r2 "$OV" run --brief --store "$ST" --env e2 "$@" "$P"; want r2 0; sourced r2 "$LB" "$LA"
cli r3 "$OV" run -q --store "$ST" --env e3 "$@" "$P"; want r3 0; sourced r3 "$LB" "$LA"
cli r4 "$OV" run -q --store "$ST" --env e4 --contract "$W/a.md" --contract "$W/b.md" "$P"; want r4 0; sourced r4 "$LA" "$LB"
finish
