#!/bin/sh
# What the CLI keeps between runs lives under $HOME, never in the judged
# files, never decides a digest when damaged, and is never used with
# --server or --no-cache. A committed project of 200 files, SQLite store
# outside HOME and the project; HOME is the scenario's own scratch folder.
# (1) After two runs and a show, the project's files are as before (`git
# status --porcelain --ignored` and the list of files under the project
# unchanged), and the runs kept at least one file under $HOME. (2) Every file the runs left under $HOME is overwritten with
# random bytes; the next two digests (run -q --store memory) equal the one
# the CLI at b9f2d9c, which kept nothing, gave these files (MAIN below), and so does the next after each such file is emptied. (3) With
# those files removed, a run with --no-cache leaves no file under $HOME and
# its digest equals MAIN. (4) With them removed, a run against the judged
# oss-verdict-server (its own HOME elsewhere) leaves no file under $HOME,
# accepts, and the digest it recorded equals MAIN.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/p"
mkdir -p "$P"
python3 -I "$HERE/gen.py" "$P" 200 1024
simple "$P"
commit "$P"
STORE="$W/outside/s.db"; mkdir -p "$W/outside"
homefiles() { find "$HOME" -type f | LC_ALL=C sort; }
projfiles() { find "$P" -path "$P/.git" -prune -o -type f -print | LC_ALL=C sort; }
# each_home_file CMD: run CMD FILE for every file under the scenario's HOME.
each_home_file() {
  homefiles > "$W/homelist"
  while read -r f; do
    case "$f" in "$HOME"/*) "$@" "$f" ;; esac
  done < "$W/homelist"
}
scramble() { head -c 4096 /dev/urandom > "$1"; }
empty() { : > "$1"; }
remove() { rm -f "$1"; }
git -C "$P" status --porcelain --ignored > "$W/status-before"
projfiles > "$W/proj-before"
MAIN=sha256:bf32eec082b7c01efd573e9504a7ccf036a5478e14c57ea1c6dd9cc7e7a05222

# (1)
"$OV" freeze --store "sqlite://$STORE" "$P" >/dev/null 2>&1
cli r1 "$OV" run -q --store "sqlite://$STORE" --env e1 "$P"; [ "$RC" = 0 ] || fail "(1) run: exit $RC $(cerr r1)"
cli r2 "$OV" run -q --store "sqlite://$STORE" --env e2 "$P"; [ "$RC" = 0 ] || fail "(1) second run: exit $RC $(cerr r2)"
cli s1 "$OV" show --store "sqlite://$STORE" --env e2 "$P"; [ "$RC" = 0 ] || fail "(1) show: exit $RC $(cerr s1)"
git -C "$P" status --porcelain --ignored > "$W/status-after"
projfiles > "$W/proj-after"
cmp -s "$W/status-before" "$W/status-after" || fail "(1) git status of the project changed: $(diff "$W/status-before" "$W/status-after" | head -3 | tr '\n' ' ')"
cmp -s "$W/proj-before" "$W/proj-after" || fail "(1) the project's files changed: $(diff "$W/proj-before" "$W/proj-after" | head -3 | tr '\n' ' ')"
kept=$(homefiles | grep -c . || true)
echo "(1) files under HOME after the runs: $kept"
[ "$kept" -gt 0 ] || fail "(1) the runs kept nothing under HOME"

# (2) damaged
each_home_file scramble
a=$(dig "$OV" "$P"); b=$(dig "$OV" "$P")
echo "(2) after random bytes: $a, $b"
[ "$a" = "$MAIN" ] && [ "$b" = "$MAIN" ] || fail "(2) with damaged files under HOME the digests are $a, $b; want $MAIN"
each_home_file empty
c=$(dig "$OV" "$P")
echo "(2) after emptying: $c"
[ "$c" = "$MAIN" ] || fail "(2) with emptied files under HOME the digest is $c; want $MAIN"

# (3) --no-cache
each_home_file remove
d=$(dig "$OV" "$P" --no-cache)
echo "(3) --no-cache: $d; files under HOME: $(homefiles | grep -c . || true)"
[ "$d" = "$MAIN" ] || fail "(3) --no-cache digest $d; want $MAIN"
[ -z "$(homefiles)" ] || fail "(3) --no-cache left files under HOME: $(homefiles | head -3 | tr '\n' ' ')"

# (4) --server
each_home_file remove
TEN="t-$R"; ADMIN=$(tok)
mkdir -p "$W/srvhome"
serve api HOME="$W/srvhome" OSS_VERDICT_CREDENTIALS="[$(cred "admin-$R" "$TEN" "$ADMIN" "$ALL")]"
cli f4 env OSS_VERDICT_TOKEN="$ADMIN" "$OV" freeze --server "$URL" --tenant "$TEN" "$P"
[ "$RC" = 0 ] || fail "(4) freeze on the server: exit $RC $(cerr f4)"
cli r4 env OSS_VERDICT_TOKEN="$ADMIN" "$OV" run --server "$URL" --tenant "$TEN" --env srv -q --format json "$P"
got=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["artifact_digest"])' "$W/r4.out" 2>/dev/null || echo none)
echo "(4) --server: exit $RC, digest $got; files under HOME: $(homefiles | grep -c . || true)"
[ "$RC" = 0 ] || fail "(4) run on the server: exit $RC $(cerr r4)"
[ "$got" = "$MAIN" ] || fail "(4) the server run's digest is $got; want $MAIN"
[ -z "$(homefiles)" ] || fail "(4) a --server run left files under HOME: $(homefiles | head -3 | tr '\n' ' ')"
finish
