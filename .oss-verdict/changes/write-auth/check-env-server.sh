#!/bin/sh
# A check the CLI runs against a server never sees the token: $OSS_VERDICT_TOKEN
# is unset in its environment and the token's value is in no variable.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
printf '%s' "$ADMIN" > "$W/token"
cat > "$W/probe.sh" <<PROBE
T=\$(cat "$W/token")
if [ -n "\${OSS_VERDICT_TOKEN+x}" ]; then echo "OSS_VERDICT_TOKEN is set in the check's environment" > "$W/seen"; exit 1; fi
if env | grep -qF "\$T"; then echo "the token's value is in the check's environment: \$(env | grep -F "\$T" | cut -d= -f1 | tr '\n' ' ')" > "$W/seen"; exit 1; fi
echo clean > "$W/seen"
PROBE
P="$W/p"; mkproj "$P" "sh $W/probe.sh"
tcli "$ADMIN" freeze freeze --server "$URL" --tenant "$T1" "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze with the token: exit $RC $(cerr freeze)"; exit 1; }
tcli "$ADMIN" run run --server "$URL" --tenant "$T1" --env "$ENVID" -q "$P"
echo "run: exit $RC; the check saw: $(cat "$W/seen" 2>/dev/null || echo nothing, it did not run)"
[ "$(cat "$W/seen" 2>/dev/null)" = clean ] || fail "the check's environment holds the token: $(cat "$W/seen" 2>/dev/null)"
[ "$RC" = 0 ] || fail "run with the token: exit $RC, want 0 (accept) $(cerr run)"
finish
