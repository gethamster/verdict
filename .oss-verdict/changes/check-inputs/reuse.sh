#!/bin/sh
# A check that declares `inputs` is not run again while they are unchanged.
# On one SQLite store. Project p, a git repository with files a/x, a/sub/z,
# ab/x, b/y and other. Its contract (no `parallel`) has chk-alpha with
# inputs = ["a"] (a folder: everything under it), chk-beta with
# inputs = ["b/y"] (one file; it passes only while a flag file outside the
# judged files exists) and chk-rest with no inputs. Each appends its id to
# a log outside the judged files. Every step changes files and commits.
#  - r1: exit 0; all three ran.
#  - `other` changed, r2: exit 0; only chk-rest ran; a second verdict is
#    stored, with three new pieces of evidence (six in all). The newest
#    evidence of chk-alpha has `reused_from` in its observation, the id of
#    r1's evidence for it, and the same `inputs_digest` (a string) as r1's;
#    chk-rest's has no `reused_from`. The verdict (`show --format json`)
#    has a limitation naming chk-alpha and one naming chk-beta, and none
#    naming chk-rest.
#  - ab/x changed, r3: only chk-rest ran (the input `a` is a folder, not a
#    prefix of names).
#  - a/sub/z changed, r4: chk-alpha and chk-rest ran. A file added under
#    a/, r5: the same. a/sub/z deleted, r6: the same.
#  - `other` changed, r7 `run --no-reuse`, without the flag: all three ran;
#    exit 1 (chk-beta fails).
#  - `other` changed, r8, still without the flag: chk-beta ran again (its
#    newest evidence is a fail, which is never reused, and the earlier pass
#    for the same inputs is not either) with chk-rest; exit 1.
#  - The flag back, `other` changed, r9: chk-beta and chk-rest ran; exit 0.
#    `other` changed, r10: only chk-rest ran.
#  - The same files in another environment, r11 `run --env e2`: all three
#    ran (nothing is reused across environments).
#  - r12 `run --redo "again"`: all three ran.
#  - The contract's version bumped to 2 and frozen, r13: all three ran
#    (nothing is reused across versions).
#  - Project q, whose two checks both declare inputs: after a first run, a
#    file outside them changes: `run` exits 0 without running a check, a
#    second verdict is stored, and `show` exits 0.
. "$(dirname "$0")/../../lib/lib.sh"
L="$W/log"; OK="$W/ok"; touch "$OK"
P="$W/p"; mkdir -p "$P"; tree "$P"; three "$P" "$L" "$OK"; commit "$P"
DB="$W/s.db"; ST="sqlite://$DB"
cli f "$OV" freeze --store "$ST" "$P"
[ "$RC" = 0 ] || { echo "FAIL: freeze with inputs: exit $RC $(cerr f)"; exit 1; }
# step NAME EXIT RAN ARGS...: run with ARGS; want exit EXIT and the checks RAN.
step() {
  sname=$1 sexit=$2 sran=$3; shift 3
  : > "$L"
  cli "$sname" "$OV" run -q --store "$ST" "$@" "$P"
  echo "$sname: exit $RC, ran [$(ran "$L")]"
  [ "$RC" = "$sexit" ] || fail "$sname: exit $RC, want $sexit $(cerr "$sname")"
  [ "$(ran "$L")" = "$sran" ] || fail "$sname ran [$(ran "$L")], want [$sran]"
}
N=0
bump() { N=$((N + 1)); echo "$N" > "$P/$1"; recommit "$P" "$1 $N"; }
ALL3=chk-alpha,chk-beta,chk-rest

step r1 0 "$ALL3"
A1=$(obs "$DB" chk-alpha id); D1=$(obs "$DB" chk-alpha inputs_digest)
case "$D1" in None|no-evidence|"") fail "r1: chk-alpha's evidence has no inputs_digest" ;; esac

bump other; step r2 0 chk-rest
[ "$(rows "$DB" verdicts)" = 2 ] || fail "after r2 the store holds $(rows "$DB" verdicts) verdicts, want 2"
[ "$(rows "$DB" evidence)" = 6 ] || fail "after r2 the store holds $(rows "$DB" evidence) pieces of evidence, want 6"
[ "$(obs "$DB" chk-alpha reused_from)" = "$A1" ] || fail "r2: chk-alpha's reused_from is $(obs "$DB" chk-alpha reused_from), want $A1 (r1's evidence)"
[ "$(obs "$DB" chk-alpha inputs_digest)" = "$D1" ] || fail "r2: chk-alpha's inputs_digest changed though a/ did not"
[ "$(obs "$DB" chk-rest reused_from)" = None ] || fail "r2: chk-rest, which ran, has reused_from"
cli s2 "$OV" show --store "$ST" --format json "$P"
python3 -I - "$W/s2.out" <<'PY' || FAILED=1
import json, sys
def find(v, k):
    if isinstance(v, dict):
        if k in v and isinstance(v[k], list):
            return v[k]
        v = list(v.values())
    if isinstance(v, list):
        for x in v:
            r = find(x, k)
            if r is not None:
                return r
try:
    lim = find(json.load(open(sys.argv[1])), "limitations") or []
except ValueError:
    print("FAIL: s2: show --format json did not print JSON"); sys.exit(1)
lim = [str(l) for l in lim]
print("r2 limitations:", lim)
bad = [c for c in ("chk-alpha", "chk-beta") if not any(c in l for l in lim)]
if bad:
    print("FAIL: r2: no limitation names %s" % ", ".join(bad)); sys.exit(1)
if any("chk-rest" in l for l in lim):
    print("FAIL: r2: a limitation names chk-rest, which ran"); sys.exit(1)
PY

bump ab/x; step r3 0 chk-rest
bump a/sub/z; step r4 0 chk-alpha,chk-rest
echo n > "$P/a/new"; recommit "$P" new; step r5 0 chk-alpha,chk-rest
git -C "$P" rm -q a/sub/z; git -C "$P" commit -qm gone; step r6 0 chk-alpha,chk-rest

rm "$OK"
bump other; step r7 1 "$ALL3" --no-reuse
bump other; step r8 1 chk-beta,chk-rest
touch "$OK"
bump other; step r9 0 chk-beta,chk-rest
bump other; step r10 0 chk-rest

step r11 0 "$ALL3" --env e2
step r12 0 "$ALL3" --redo again

three "$P" "$L" "$OK" 2; recommit "$P" v2
cli f2 "$OV" freeze --store "$ST" "$P"; want f2 0
step r13 0 "$ALL3"

Q="$W/q"; mkdir -p "$Q/src" "$Q/docs"; echo 0 > "$Q/src/s"; echo 0 > "$Q/docs/d"; echo 0 > "$Q/notes"
LQ="$W/qlog"; : > "$LQ"
{ checki q1 "echo q1 >> $LQ" '["src"]'; checki q2 "echo q2 >> $LQ" '["docs"]'; } | mk "$Q" .oss-verdict/contract.toml q
commit "$Q"
DBQ="$W/q.db"; STQ="sqlite://$DBQ"
cli qf "$OV" freeze --store "$STQ" "$Q"; want qf 0
cli q1 "$OV" run -q --store "$STQ" "$Q"; want q1 0
[ "$(ran "$LQ")" = q1,q2 ] || fail "q1 ran [$(ran "$LQ")], want [q1,q2]"
echo 1 > "$Q/notes"; recommit "$Q" notes; : > "$LQ"
cli q2 "$OV" run -q --store "$STQ" "$Q"; want q2 0
[ -z "$(ran "$LQ")" ] || fail "q2 ran [$(ran "$LQ")], want no check"
[ "$(rows "$DBQ" verdicts)" = 2 ] || fail "after q2 the store holds $(rows "$DBQ" verdicts) verdicts, want 2"
cli q3 "$OV" show -q --store "$STQ" "$Q"; want q3 0
finish
