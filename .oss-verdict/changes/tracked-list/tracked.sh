#!/bin/sh
# A tree that has no git index can be judged like the checkout it was made
# from. On one SQLite store. Repository r: files a, gen/data.import and
# .gitignore (`*.import`, `out/`), with gen/data.import committed although
# it is ignored (git add -f), and a contract whose check is `true`.
# Stage t is `git archive HEAD` of r unpacked, then `git init` with nothing
# added: git has no index there, so it calls gen/data.import ignored. The
# list l (outside both) is `git ls-tree -r --name-only HEAD` of r: one path
# per line, from the judged root.
#  - In r: freeze, run: exit 0. Its artifact digest is D.
#  - In t, `show`: exit 2 (gen/data.import is left out, so the files differ).
#  - In t, `show --tracked-list l`: exit 0, and the same digest D. The same
#    with OSS_VERDICT_TRACKED_LIST=l instead of the flag.
#  - In t, `run --tracked-list l --env e2`: exit 0, artifact digest D.
#  - Ignored files the list does not name (out/x, junk.import) change
#    nothing: `show --tracked-list l` still exits 0.
#  - gen/data.import changed in t: `show --tracked-list l` exits 2.
#  - A list that names a file t does not hold is fine (exit 2 again here,
#    not 3). A list with an absolute path, one with `../x`, and a list file
#    that does not exist: each `show` exits 3.
#  - `show --tracked-list l --commit HEAD` in r: exit 3 (a commit has its
#    own index).
#  - Project w, like r, whose check appends to gen/data.import: unpacked
#    and `git init`ed the same way, `run --tracked-list` exits 3 and stderr
#    names gen/data.import (a check may not change a judged file); without
#    the list the run exits 0 (the file is ignored there).
. "$(dirname "$0")/../../lib/lib.sh"
DB="$W/s.db"; ST="sqlite://$DB"
# repo DIR RUN: a repository like r whose check runs RUN.
repo() {
  mkdir -p "$1/gen"; echo a > "$1/a"; echo data > "$1/gen/data.import"
  printf '*.import\nout/\n' > "$1/.gitignore"
  checki c "$2" | mk "$1" .oss-verdict/contract.toml "$3"
  git -C "$1" init -q; git -C "$1" add -A; git -C "$1" add -f gen/data.import; git -C "$1" commit -qm c
}
# stage FROM TO: FROM's HEAD unpacked into TO, a repository with no index.
stage() { mkdir -p "$2"; git -C "$1" archive HEAD | tar -x -C "$2"; git -C "$2" init -q; }
# digest_of NAME: the artifact digest in NAME's JSON output.
digest_of() {
  python3 -I -c 'import json, sys
def find(v):
    if isinstance(v, dict):
        if isinstance(v.get("artifact_digest"), str):
            return v["artifact_digest"]
        v = list(v.values())
    if isinstance(v, list):
        for x in v:
            r = find(x)
            if r:
                return r
try:
    print(find(json.load(open(sys.argv[1]))))
except ValueError:
    print("not-json")' "$W/$1.out"
}
R="$W/r"; repo "$R" true main
git -C "$R" ls-files --error-unmatch gen/data.import >/dev/null 2>&1 || { echo "FAIL: setup: gen/data.import is not tracked in r"; exit 1; }
T="$W/t"; stage "$R" "$T"
[ -f "$T/gen/data.import" ] || { echo "FAIL: setup: the stage lacks gen/data.import"; exit 1; }
LIST="$W/l"; git -C "$R" ls-tree -r --name-only HEAD > "$LIST"

cli f "$OV" freeze --store "$ST" "$R"; want f 0
cli r1 "$OV" run -q --store "$ST" --format json "$R"; want r1 0
DG=$(digest_of r1); echo "r: $DG"
case "$DG" in sha256:*) ;; *) echo "FAIL: setup: no artifact digest in r1's JSON: $DG"; exit 1 ;; esac

cli t0 "$OV" show --store "$ST" "$T"; want t0 2
cli t1 "$OV" show --store "$ST" --format json --tracked-list "$LIST" "$T"; want t1 0
[ "$(digest_of t1)" = "$DG" ] || fail "t1: with the list the stage's digest is $(digest_of t1), want r's $DG"
cli t2 env OSS_VERDICT_TRACKED_LIST="$LIST" "$OV" show --store "$ST" --format json "$T"; want t2 0
[ "$(digest_of t2)" = "$DG" ] || fail "t2: with the variable the stage's digest is $(digest_of t2), want $DG"
cli t3 "$OV" run -q --store "$ST" --format json --tracked-list "$LIST" --env e2 "$T"; want t3 0
[ "$(digest_of t3)" = "$DG" ] || fail "t3: the run's digest is $(digest_of t3), want $DG"

mkdir -p "$T/out"; echo x > "$T/out/x"; echo j > "$T/junk.import"
cli t4 "$OV" show --store "$ST" --tracked-list "$LIST" "$T"; want t4 0

echo changed > "$T/gen/data.import"
cli t5 "$OV" show --store "$ST" --tracked-list "$LIST" "$T"; want t5 2
{ cat "$LIST"; echo "not/in/the/stage"; } > "$W/l-more"
cli t6 "$OV" show --store "$ST" --tracked-list "$W/l-more" "$T"; want t6 2
{ cat "$LIST"; echo "$W/abs"; } > "$W/l-abs"
cli t7 "$OV" show --store "$ST" --tracked-list "$W/l-abs" "$T"; want t7 3
{ cat "$LIST"; echo "../x"; } > "$W/l-up"
cli t8 "$OV" show --store "$ST" --tracked-list "$W/l-up" "$T"; want t8 3
cli t9 "$OV" show --store "$ST" --tracked-list "$W/no-such-list" "$T"; want t9 3
cli t10 "$OV" show --store "$ST" --tracked-list "$LIST" --commit HEAD "$R"; want t10 3

RW="$W/rw"; repo "$RW" "echo more >> gen/data.import" w
TW="$W/tw"; stage "$RW" "$TW"; LW="$W/lw"; git -C "$RW" ls-tree -r --name-only HEAD > "$LW"
cli wf "$OV" freeze --store "$ST" "$RW"; want wf 0
cli w1 "$OV" run -q --store "$ST" --tracked-list "$LW" "$TW"; want w1 3
grep -q 'gen/data.import' "$W/w1.err" || fail "w1: stderr does not name gen/data.import: $(cerr w1)"
TW2="$W/tw2"; stage "$RW" "$TW2"
cli w2 "$OV" run -q --store "$ST" "$TW2"; want w2 0
finish
