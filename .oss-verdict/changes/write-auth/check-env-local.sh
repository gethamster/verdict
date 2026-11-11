#!/bin/sh
# With $OSS_VERDICT_TOKEN set, a check the CLI runs over an in-process store
# (memory, a sqlite:// file, the default local SQLite) never sees it either.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
T=$(tok); printf '%s' "$T" > "$W/token"
cat > "$W/probe.sh" <<PROBE
T=\$(cat "$W/token")
if [ -n "\${OSS_VERDICT_TOKEN+x}" ]; then echo "OSS_VERDICT_TOKEN is set in the check's environment" > "$W/seen"; exit 1; fi
if env | grep -qF "\$T"; then echo "the token's value is in the check's environment: \$(env | grep -F "\$T" | cut -d= -f1 | tr '\n' ' ')" > "$W/seen"; exit 1; fi
echo clean > "$W/seen"
PROBE
P="$W/p"; mkproj "$P" "sh $W/probe.sh"
saw() { # WHERE
  s=$(cat "$W/seen" 2>/dev/null || echo "nothing: the check did not run")
  echo "$1: run exit $RC; the check saw: $s"
  [ "$s" = clean ] || fail "$1: $s"
  [ "$RC" = 0 ] || fail "$1: run exit $RC, want 0 $(cerr "$1")"
  rm -f "$W/seen"
}
tcli "$T" memory run --store memory -q "$P"; saw memory
S="sqlite://$W/local.db"
tcli "$T" sqlite-freeze freeze --store "$S" "$P"; [ "$RC" = 0 ] || fail "freeze --store sqlite with a token set: exit $RC $(cerr sqlite-freeze)"
tcli "$T" sqlite run --store "$S" -q "$P"; saw sqlite
tcli "$T" default-freeze freeze "$P"; [ "$RC" = 0 ] || fail "freeze to the default store with a token set: exit $RC $(cerr default-freeze)"
tcli "$T" default run -q "$P"; saw default
finish
