#!/bin/sh
# Whatever it remembers between runs, the digest is what it was before the
# CLI kept anything. A committed project (300 files in folders, an
# executable, a symlink, an ignored build folder), the same on every run,
# goes through the steps below. After each one the CLI's digest (from
# `run -q --store memory --format json`) is taken twice in a row (the second
# can use whatever the first left behind) and once with --no-cache; all
# three equal the digest the CLI at b9f2d9c, which kept nothing between
# runs, gave the same files (the constants below), and each step that
# changes judged bytes has another digest. Steps: (0) as committed; (1) a
# file rewritten with
# other bytes of the same size, its mtime set back to the old one to the
# nanosecond; (2) chmod +x on a file; (3) a file replaced by a symlink; (4) a
# file deleted; (5) an untracked file added; (6) a file renamed; (7) right
# after a run, within the same second, a file rewritten with the same size
# and its mtime set back; (8) an ignored file changed (the digest does not
# change); (9) a file rewritten with the same bytes (no change); (10) a file
# whose content and size change while its mtime is set back; (11) the same
# as (1) on a second file, with HOME's files the earlier runs left (other
# than the git config) moved away first.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/p"
mkdir -p "$P/build"
python3 -I "$HERE/gen.py" "$P" 300 2048
printf '#!/bin/sh\necho hi\n' > "$P/tool.sh"
ln -s src/d0000/f00000.txt "$P/link"
printf 'build/\n' > "$P/.gitignore"
echo out > "$P/build/out"
simple "$P"
commit "$P"
F() { printf '%s/src/d%04d/f%05d.txt' "$P" "$(($1 / 100))" "$1"; }
# same_size_back FILE [GROW]: rewrite FILE with other bytes (GROW: one byte
# more), then set its access and modification times back to the old ones, to
# the nanosecond.
same_size_back() {
  python3 -I - "$1" "${2:-}" <<'PY'
import os, sys
p, grow = sys.argv[1], sys.argv[2]
st = os.stat(p)
data = open(p, "rb").read()
new = bytes((b + 1) % 256 for b in data) + (b"x" if grow else b"")
with open(p, "wb") as f:
    f.write(new)
os.utime(p, ns=(st.st_atime_ns, st.st_mtime_ns))
PY
}
# step NAME WANT: the CLI's three digests of the files as they are now are
# sha256:WANT, the digest the CLI at b9f2d9c gave them.
step() {
  sname=$1 main="sha256:$2"
  a=$(dig "$OV" "$P"); b=$(dig "$OV" "$P"); c=$(dig "$OV" "$P" --no-cache)
  echo "($sname) expected $main; got $a, $b, --no-cache $c"
  [ "$a" = "$main" ] || fail "($sname) the first digest is $a, want $main"
  [ "$b" = "$main" ] || fail "($sname) the second digest in a row is $b, want $main"
  [ "$c" = "$main" ] || fail "($sname) the --no-cache digest is $c, want $main"
}

step 0 dd1aaddd91f3b9def6c92984e7aafa494f2d016411c3a9b215357f7e43e90c65
same_size_back "$(F 1)"; step 1 38a37aef074067e177e9bda21a8e223402a5c17c070bb4e7c34053c8f1da5dd9
chmod +x "$(F 2)"; step 2 2469a0b33dc6fccbb34e090e47652fae9dc7cbd2dc612bea2bbfbcc51cd5e979
rm "$(F 3)"; ln -s f00000.txt "$(F 3)"; step 3 7beb364d41b7b4158f0c6cbfc22d03449cd3dd5bb787cc727d9716e9e993465d
rm "$(F 4)"; step 4 873642492b64a61d90d2c4de53799ba4dd016ce62de9e0418e9780698f988fc4
echo new > "$P/src/new.txt"; step 5 08836491aec794abc46ae9b68a770710e9eafb20e85a35050672f3898878b512
mv "$(F 5)" "$P/src/d0000/renamed.txt"; step 6 4ad26be15af9f627f84d0ac4163feb41dae0c4356a67a8cc5e9dca77b3b12ebb
dig "$OV" "$P" >/dev/null; same_size_back "$(F 6)"; step 7 35ee41fed333f33c68c6edd62321c3c52a4d79a9fb4009a4ce94a256f2a64165
echo changed >> "$P/build/out"; step 8 35ee41fed333f33c68c6edd62321c3c52a4d79a9fb4009a4ce94a256f2a64165
cp "$(F 7)" "$W/copy7"; cat "$W/copy7" > "$(F 7)"; step 9 35ee41fed333f33c68c6edd62321c3c52a4d79a9fb4009a4ce94a256f2a64165
same_size_back "$(F 8)" grow; step 10 6dff9d86d3d05ca5bc50de9b1445fcd1aa121b79f3cf229f9c3312a2b7a4e8ec
mkdir -p "$W/moved"
find "$HOME" -type f > "$W/homelist"
n=0
while read -r f; do
  case "$f" in "$HOME"/*) n=$((n + 1)); mv "$f" "$W/moved/$n" ;; esac
done < "$W/homelist"
same_size_back "$(F 9)"; step 11 3195945de5b0793612cdb0ca2f33b15ce6b0a05ecedc6e3db273c931c33734b0
finish
