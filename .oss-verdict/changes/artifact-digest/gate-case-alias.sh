#!/bin/sh
# On a case-insensitive file system, a gate's show --commit never accepts a
# commit whose fresh clone fails, even when folders X/ and x/ alias each other.
. "$(dirname "$0")/setup.sh"
S="sqlite://$W/store.db"
P="$W/origin"; mkproj "$P" "grep -q \\\"\$(printf '\\\\r')\\\" X/f.txt"
mkdir -p "$P/X"; printf 'ok\n' > "$P/X/!a"; printf '# none\n' > "$P/X/.gitattributes"; printf 'ok\r\n' > "$P/X/f.txt"
git -C "$P" add -A; git -C "$P" commit -qm A; CA=$(git -C "$P" rev-parse HEAD); git -C "$P" branch a
"$OV" freeze --store "$S" "$P" >/dev/null 2>&1
GA=$(printf 'f.txt text eol=crlf\n' | git -C "$P" hash-object -w --stdin)
GN=$(printf '# none\n' | git -C "$P" hash-object -w --stdin)
LF=$(printf 'ok\n' | git -C "$P" hash-object -w --stdin)
TX=$(printf '100644 blob %s\t.gitattributes\n' "$GA" | git -C "$P" mktree)
Tx=$(printf '100644 blob %s\t!a\n100644 blob %s\t.gitattributes\n100644 blob %s\tf.txt\n' "$LF" "$GN" "$LF" | git -C "$P" mktree)
OVD=$(git -C "$P" rev-parse HEAD:.oss-verdict)
TB=$(printf '040000 tree %s\t.oss-verdict\n040000 tree %s\tX\n040000 tree %s\tx\n' "$OVD" "$TX" "$Tx" | git -C "$P" mktree)
CB=$(git -C "$P" commit-tree "$TB" -p "$CA" -m B); git -C "$P" branch b "$CB"
set +e
git clone -q -b a "$P" "$W/ca"; "$OV" run --store "$S" --env ci-mac -q "$W/ca" >/dev/null 2>&1; RA=$?
git clone -q -b b "$P" "$W/cb" 2>/dev/null; "$OV" run --store "$S" --env ci-mac -q "$W/cb" >/dev/null 2>&1; RB=$?
"$OV" show --store "$S" --env ci-mac --format json --commit "$CB" "$P" > "$W/g" 2>/dev/null; RG=$?
set -e
echo "CI on A: exit $RA; CI on B: exit $RB; gate on B: exit $RG"
[ "$RA" = 0 ] || { echo "FAIL: setup, A was not accepted"; exit 1; }
if [ "$RG" = 0 ]; then echo "FAIL: the gate accepted a commit whose fresh clone fails"; exit 1; fi
echo "PASS"
