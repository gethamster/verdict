#!/bin/sh
# Several `--contract` files are each a contract of its own. Project r (one
# file, committed) and, outside it, three documents whose contract blocks
# hold a contract for project p: scope.md (thread scope, check `true`),
# yes.md (thread yes, check `true`) and no.md (thread no, check `false`).
#  - Each document frozen alone, on a store of its own (alone.db): exit 0.
#  - On s.db, `freeze` with `--contract` for scope.md, no.md and yes.md, in
#    that order: exit 0, stdout is the three lines the freezes alone printed,
#    in that order (the same contracts, by their digests), and the store
#    holds 3 contracts.
#  - `run -q --env e1` with scope.md and yes.md: exit 0, and stdout is
#    exactly `local/p/scope v1 accept` then `local/p/yes v1 accept`.
#  - `run -q --env e2` with no.md and scope.md: exit 1, and stdout is
#    exactly `local/p/no v1 reject` then `local/p/scope v1 accept`. The
#    store then holds 4 verdicts: one per contract and run.
#  - `run --brief --env e3` with all three: exit 1, stdout is the three
#    lines in the order given, and stderr holds two `## oss-verdict: ACCEPT`
#    headings and one `## oss-verdict: REJECT`.
#  - Alone, on alone.db, `run -q` with scope.md exits 0 and with no.md
#    exits 1: the decisions the documents got together.
#  - `show --env e2` with no.md and scope.md: exit 1, and stdout is what
#    that run printed. `show -q --env e1` with scope.md and yes.md: exit 0
#    and nothing on stdout.
#  - `run -q --all` with scope.md and yes.md: exit 3.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; commit "$P"
# doc NAME RUN: $W/NAME.md, a document whose contract, for thread NAME, has
# the check RUN.
doc() {
  check a "$2" | mk "$W" tmp.toml "$1"
  { printf '# %s\n\nWhat is built.\n\n```toml oss-verdict-contract\n' "$1"; cat "$W/tmp.toml"; printf '```\n'; } > "$W/$1.md"
}
doc scope true; doc yes true; doc no false
DB="$W/s.db"; ST="sqlite://$DB"; ALONE="sqlite://$W/alone.db"
# says NAME TEXT: NAME's stdout is exactly TEXT.
says() {
  [ "$(cat "$W/$1.out")" = "$2" ] || fail "$1: stdout is not \"$2\": $(head -c 300 "$W/$1.out" | tr '\n' '|') $(cerr "$1")"
}

for n in scope no yes; do
  cli "a-$n" "$OV" freeze --store "$ALONE" --contract "$W/$n.md" "$P"; want "a-$n" 0
done
cli f "$OV" freeze --store "$ST" --contract "$W/scope.md" --contract "$W/no.md" --contract "$W/yes.md" "$P"; want f 0
cat "$W/a-scope.out" "$W/a-no.out" "$W/a-yes.out" > "$W/alone.out"
cmp -s "$W/f.out" "$W/alone.out" || fail "f: stdout is not the three freezes' lines: $(tr '\n' '|' < "$W/f.out")"
[ "$(lines "$W/alone.out")" = 3 ] || fail "setup: the freezes alone printed $(lines "$W/alone.out") lines, want 3"
if [ -f "$DB" ]; then
  [ "$(rows "$DB" eval_contracts)" = 3 ] || fail "f: the store holds $(rows "$DB" eval_contracts) contracts, want 3"
else
  fail "f: nothing was frozen"
fi

cli r1 "$OV" run -q --store "$ST" --env e1 --contract "$W/scope.md" --contract "$W/yes.md" "$P"; want r1 0
says r1 "local/p/scope v1 accept
local/p/yes v1 accept"
cli r2 "$OV" run -q --store "$ST" --env e2 --contract "$W/no.md" --contract "$W/scope.md" "$P"; want r2 1
says r2 "local/p/no v1 reject
local/p/scope v1 accept"
if [ -f "$DB" ]; then
  [ "$(verdicts "$DB")" = 4 ] || fail "the store holds $(verdicts "$DB") verdicts, want 4"
fi
cli r3 "$OV" run --brief --store "$ST" --env e3 --contract "$W/scope.md" --contract "$W/no.md" --contract "$W/yes.md" "$P"; want r3 1
says r3 "local/p/scope v1 accept
local/p/no v1 reject
local/p/yes v1 accept"
n=$(grep -c '^## oss-verdict: ACCEPT' "$W/r3.err" || true)
[ "$n" = 2 ] || fail "r3: stderr holds $n accepting verdicts, want 2"
n=$(grep -c '^## oss-verdict: REJECT' "$W/r3.err" || true)
[ "$n" = 1 ] || fail "r3: stderr holds $n rejecting verdicts, want 1"

cli a1 "$OV" run -q --store "$ALONE" --contract "$W/scope.md" "$P"; want a1 0
cli a2 "$OV" run -q --store "$ALONE" --contract "$W/no.md" "$P"; want a2 1

cli s1 "$OV" show --store "$ST" --env e2 --contract "$W/no.md" --contract "$W/scope.md" "$P"; want s1 1
cmp -s "$W/s1.out" "$W/r2.out" || fail "s1: stdout is not the run's: $(tr '\n' '|' < "$W/s1.out")"
cli s2 "$OV" show -q --store "$ST" --env e1 --contract "$W/scope.md" --contract "$W/yes.md" "$P"; want s2 0
[ ! -s "$W/s2.out" ] || fail "s2: show -q printed: $(head -c 200 "$W/s2.out")"

cli x1 "$OV" run -q --store "$ST" --all --contract "$W/scope.md" --contract "$W/yes.md" "$P"; want x1 3
finish
