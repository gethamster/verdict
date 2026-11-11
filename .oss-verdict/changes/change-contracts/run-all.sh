#!/bin/sh
# `run --all` judges the standing contract and every change contract, and
# `freeze --all` freezes them. On one SQLite store. Project p, a git
# repository, holds .oss-verdict/contract.toml (thread main, check m) and
# .oss-verdict/changes/one/contract.toml and .../two/contract.toml (threads
# one and two, checks o and t). Each check appends its name to a log outside
# the judged files; o passes only while a flag file exists.
#  - `run --all` before any freeze: exit 3, no check ran.
#  - `freeze --all` exits 0. With the flag, a1 `run --all`: exit 0; m, o and
#    t each ran once, main first; stdout has exactly three non-empty lines,
#    one naming each of `p/main v1`, `p/one v1` and `p/two v1`, each holding
#    "accept" (any case); the store holds three verdicts.
#  - A file changed (committed) and no flag, a2 `run --all`: exit 1; the
#    `p/one v1` line holds "reject", the others "accept"; six verdicts.
#  - Another change, no flag, a3 `run --all --fail-fast`: exit 1; m and o
#    ran, t did not; no verdict for two (eight verdicts in all).
#  - Plain `run` (no --all) judges only the standing contract.
. "$(dirname "$0")/../../lib/lib.sh"
L="$W/log"; : > "$L"; OK="$W/ok"
P="$W/p"; mkdir -p "$P"
check m "echo m >> $L" | mk "$P" .oss-verdict/contract.toml main
check o "echo o >> $L; test -e $OK" | mk "$P" .oss-verdict/changes/one/contract.toml one
check t "echo t >> $L" | mk "$P" .oss-verdict/changes/two/contract.toml two
echo 0 > "$P/n"; commit "$P"
DB="$W/s.db"; ST="sqlite://$DB"
ran() { tr '\n' ',' < "$L"; }
# line NAME KEY WORD: NAME's stdout has exactly one line holding KEY, and it holds WORD.
line() {
  n=$(grep -c -F "$2" "$W/$1.out" || true)
  [ "$n" = 1 ] || { fail "$1: $n lines name $2, want 1"; return; }
  grep -F "$2" "$W/$1.out" | grep -qi "$3" || fail "$1: the line for $2 does not say $3: $(grep -F "$2" "$W/$1.out")"
}
three() { n=$(grep -c . "$W/$1.out" || true); [ "$n" = 3 ] || fail "$1: stdout has $n non-empty lines, want 3"; }

cli a0 "$OV" run -q --store "$ST" --all "$P"; want a0 3
[ ! -s "$L" ] || fail "a0 ran a check before anything was frozen"
cli fa "$OV" freeze --store "$ST" --all "$P"
[ "$RC" = 0 ] || { echo "FAIL: freeze --all: exit $RC $(cerr fa)"; exit 1; }

touch "$OK"
cli a1 "$OV" run -q --store "$ST" --all "$P"; want a1 0
echo "a1 ran $(ran)"; cat "$W/a1.out"
case "$(ran)" in m,o,t,|m,t,o,) ;; *) fail "a1 ran $(ran), want m first, then o and t once each" ;; esac
three a1; for k in main one two; do line a1 "p/$k v1" accept; done
[ "$(verdicts "$DB")" = 3 ] || fail "after a1 the store holds $(verdicts "$DB") verdicts, want 3"

rm "$OK"; echo 1 > "$P/n"; recommit "$P" n1
cli a2 "$OV" run -q --store "$ST" --all "$P"; want a2 1
three a2; line a2 "p/main v1" accept; line a2 "p/one v1" reject; line a2 "p/two v1" accept
[ "$(verdicts "$DB")" = 6 ] || fail "after a2 the store holds $(verdicts "$DB") verdicts, want 6"

echo 2 > "$P/n"; recommit "$P" n2; : > "$L"
cli a3 "$OV" run -q --store "$ST" --all --fail-fast "$P"; want a3 1
echo "a3 ran $(ran)"
[ "$(ran)" = m,o, ] || fail "a3 ran $(ran), want m,o, (two never starts)"
[ "$(verdicts "$DB")" = 8 ] || fail "after a3 the store holds $(verdicts "$DB") verdicts, want 8"

echo 3 > "$P/n"; recommit "$P" n3; : > "$L"
cli s1 "$OV" run -q --store "$ST" "$P"; want s1 0
[ "$(ran)" = m, ] || fail "a plain run ran $(ran), want only m"
finish
