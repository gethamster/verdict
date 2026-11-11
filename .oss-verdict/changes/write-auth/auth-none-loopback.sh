#!/bin/sh
# With OSS_VERDICT_AUTH=none and no OSS_VERDICT_ADDR, the server listens on
# 127.0.0.1 only: every TCP socket its process listens on (lsof, by its pid)
# is on 127.0.0.1.
# Could not run (exit 127) without lsof, or when the default address is taken
# on this machine, so the server exits saying the address is in use.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
command -v lsof >/dev/null 2>&1 || { echo "could not run: no lsof on PATH"; exit 127; }
LOG="$W/loopback.log"
env DATABASE_URL="sqlite://$W/loopback.db" OSS_VERDICT_AUTH=none RUST_LOG=info "$SRV" >"$LOG" 2>&1 &
LPID=$!; SPIDS="$SPIDS $LPID"
i=0; L=""
while [ $i -lt 300 ]; do
  if ! kill -0 "$LPID" 2>/dev/null; then
    if grep -qiE 'address (is )?already in use|in use' "$LOG"; then
      echo "could not run: the default address is taken here: $(tail -c 400 "$LOG" | tr '\n' ' ')"; exit 127
    fi
    echo "FAIL: the server exited: $(tail -c 400 "$LOG" | tr '\n' ' ')"; exit 1
  fi
  L=$(lsof -nP -a -p "$LPID" -iTCP -sTCP:LISTEN -Fn 2>/dev/null | sed -n 's/^n//p')
  [ -n "$L" ] && break
  sleep 0.1; i=$((i + 1))
done
[ -n "$L" ] || { echo "FAIL: the server listens nowhere after 30s"; exit 1; }
echo "listening on: $(echo $L)"
for a in $L; do
  case "$a" in 127.0.0.1:*) ;; *) fail "it listens on $a, not only on 127.0.0.1" ;; esac
done
finish
