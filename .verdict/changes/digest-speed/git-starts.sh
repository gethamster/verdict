#!/bin/sh
# Fewer git starts. A `git` first on PATH that logs each start and runs the
# real git counts them. On a committed project with an ignored folder and an
# untracked file, whose one check is `true` (which starts no git): `show`
# starts git at most 3 times, and `run -q --store memory` at most 3 times
# (the CLI at b9f2d9c started it 6 times for each). Both still work: show
# exits 2 (no verdict), run accepts.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/p"
mkdir -p "$P/build"
python3 -I "$HERE/gen.py" "$P" 100 512
printf 'build/\n' > "$P/.gitignore"
echo out > "$P/build/out"
simple "$P"
commit "$P"
echo untracked > "$P/new.txt"
# The logging git: appends its arguments to $GITLOG, then runs the real git.
export REALGIT
REALGIT=$(command -v git)
SHIM="$W/shim"
mkdir -p "$SHIM"
cat > "$SHIM/git" <<'EOF'
#!/bin/sh
printf '%s\n' "$*" >> "$GITLOG"
exec "$REALGIT" "$@"
EOF
chmod +x "$SHIM/git"
# starts NAME CMD...: run CMD with the logging git first on PATH; sets N to
# the number of git starts.
starts() {
  sname=$1; shift
  : > "$W/$sname.gitlog"
  cli "$sname" env GITLOG="$W/$sname.gitlog" PATH="$SHIM:$PATH" "$@"
  N=$(grep -c . "$W/$sname.gitlog" || true)
}
"$OV" freeze --store "sqlite://$W/s.db" "$P" >/dev/null 2>&1
starts show "$OV" show --store "sqlite://$W/s.db" "$P"; nshow=$N; src=$RC
starts run "$OV" run -q --store memory "$P"; nrun=$N; rrc=$RC
echo "git starts: show $nshow (exit $src), run $nrun (exit $rrc)"
sed 's/^/  run: git /' "$W/run.gitlog" | sed 's/-c [^ ]* //g'
[ "$nshow" -le 3 ] || fail "show starts git $nshow times, want at most 3"
[ "$nrun" -le 3 ] || fail "run starts git $nrun times, want at most 3"
[ "$src" = 2 ] || fail "show: exit $src, want 2 (no verdict) $(cerr show)"
[ "$rrc" = 0 ] || fail "run: exit $rrc, want 0 $(cerr run)"
finish
