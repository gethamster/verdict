#!/bin/sh
# A token_sha256 that is not 64 hex characters stops the server with a message
# naming token_sha256. When the value is a pasted token, the message never
# repeats it.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
GOOD=$(cred "a-$R" "$T1" "$(tok)" '"read"')
bad() { # NAME VALUE
  refuses "$1" OSS_VERDICT_CREDENTIALS="[$GOOD,{\"caller_id\":\"b-$R\",\"tenant_id\":\"$T1\",\"token_sha256\":\"$2\",\"allowed_operations\":[\"read\"]}]" \
    && says "$1" 'token_sha256|sha-?256' "names token_sha256"
}
H=$(sha "$(tok)")
bad short-63 "$(printf '%s' "$H" | cut -c1-63)" || true
bad long-65 "${H}0" || true
bad non-hex "$(printf '%s' "$H" | cut -c1-63)g" || true
bad empty "" || true
PASTED=$(tok)
if bad pasted-token "$PASTED"; then
  printf '%s' "$OUT" | grep -qF "$PASTED" && fail "pasted-token: the message repeats the pasted token"
  printf '%s' "$OUT" | grep -qF "$(printf '%s' "$PASTED" | cut -c5-28)" && fail "pasted-token: the message repeats part of the pasted token"
fi
finish
