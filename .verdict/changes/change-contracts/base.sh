#!/bin/sh
# With `--base REV`, `run --all` still judges every contract REV holds, so
# the work cannot drop or weaken one. On one SQLite store. Project p, a git
# repository: commit B holds the standing contract (check m) and
# .verdict/changes/one/contract.toml (check o); both are frozen. Each
# check appends its name to a log outside the judged files.
#  - At B, `run --all --base HEAD`: exit 0.
#  - changes/one deleted (committed): `run --all --base B` exits 3, its
#    stderr names changes/one, and no check ran. Without --base the same
#    files also exit 3 because the full set was frozen locally.
#  - changes/one restored with its check's command changed and the same
#    version (committed): `run --all --base B` exits 3, no check ran.
#  - changes/one as in B, and a new changes/two (check t) added and frozen
#    (committed): `run --all --base B` exits 0 and ran m, o and t.
#  - changes/one bumped to version 2 with its command changed, and frozen
#    (committed): `run --all --base B` exits 0 and names `p/one v2`.
#  - A REV that does not exist: exit 3.
. "$(dirname "$0")/../../lib/lib.sh"
L="$W/log"; : > "$L"
P="$W/p"; mkdir -p "$P"
check m "echo m >> $L" | mk "$P" .verdict/contract.toml main
check o "echo o >> $L" | mk "$P" .verdict/changes/one/contract.toml one
commit "$P"; B=$(git -C "$P" rev-parse HEAD)
DB="$W/s.db"; ST="sqlite://$DB"
ran() { tr '\n' ',' < "$L"; }
cli fa "$OV" freeze --store "$ST" --all "$P"
[ "$RC" = 0 ] || { echo "FAIL: freeze --all: exit $RC $(cerr fa)"; exit 1; }
cli b0 "$OV" run -q --store "$ST" --all --base HEAD "$P"; want b0 0

cp "$P/.verdict/changes/one/contract.toml" "$W/one.keep"
git -C "$P" rm -q -r .verdict/changes/one; git -C "$P" commit -qm drop; : > "$L"
cli b1 "$OV" run -q --store "$ST" --all --base "$B" "$P"; want b1 3
grep -q 'changes/one' "$W/b1.err" || fail "b1: stderr does not name changes/one: $(cerr b1)"
[ ! -s "$L" ] || fail "b1 ran $(ran)"
cli b1n "$OV" run -q --store "$ST" --all "$P"; want b1n 3
grep -q 'changes/one' "$W/b1n.err" || fail "b1n: stderr does not name changes/one: $(cerr b1n)"
[ ! -s "$L" ] || fail "b1n ran $(ran)"

: > "$L"
check o "echo o >> $L; true" | mk "$P" .verdict/changes/one/contract.toml one; recommit "$P" weaken
cli b2 "$OV" run -q --store "$ST" --all --base "$B" "$P"; want b2 3
[ ! -s "$L" ] || fail "b2 ran $(ran)"

cp "$W/one.keep" "$P/.verdict/changes/one/contract.toml"
check t "echo t >> $L" | mk "$P" .verdict/changes/two/contract.toml two; recommit "$P" add
cli f2 "$OV" freeze --store "$ST" --all "$P"; want f2 0
: > "$L"
cli b3 "$OV" run -q --store "$ST" --all --base "$B" "$P"; want b3 0
case "$(ran)" in m,o,t,|m,t,o,) ;; *) fail "b3 ran $(ran), want m, o and t" ;; esac

VERSION=2; check o "echo o >> $L; true" | mk "$P" .verdict/changes/one/contract.toml one; VERSION=1
recommit "$P" v2
cli f3 "$OV" freeze --store "$ST" --all "$P"; want f3 0
cli b4 "$OV" run -q --store "$ST" --all --base "$B" "$P"; want b4 0
grep -q -F 'p/one v2' "$W/b4.out" || fail "b4 does not name p/one v2: $(cat "$W/b4.out")"
cli b5 "$OV" run -q --store "$ST" --all --base no-such-rev "$P"; want b5 3
finish
