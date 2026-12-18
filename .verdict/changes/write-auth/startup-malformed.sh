#!/bin/sh
# A credential list that is not a JSON array of complete entries stops the
# server with a message naming the variable (and a missing field), and never
# repeats a token pasted as an entry.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
H=$(sha "$(tok)")
refuses not-json OSS_VERDICT_CREDENTIALS='not json' && says not-json 'OSS_VERDICT_CREDENTIALS' "names the variable"
refuses empty-string OSS_VERDICT_CREDENTIALS='' && says empty-string 'OSS_VERDICT_CREDENTIALS' "names the variable"
refuses object OSS_VERDICT_CREDENTIALS="{\"caller_id\":\"a\",\"tenant_id\":\"t\",\"token_sha256\":\"$H\",\"allowed_operations\":[\"read\"]}" \
  && says object 'OSS_VERDICT_CREDENTIALS' "names the variable"
refuses string-entry OSS_VERDICT_CREDENTIALS='["a token"]' && says string-entry 'OSS_VERDICT_CREDENTIALS' "names the variable"
refuses no-hash OSS_VERDICT_CREDENTIALS='[{"caller_id":"a","tenant_id":"t","allowed_operations":["read"]}]' && {
  says no-hash 'OSS_VERDICT_CREDENTIALS' "names the variable"; says no-hash 'token_sha256' "names the missing field"; }
refuses no-tenant OSS_VERDICT_CREDENTIALS="[{\"caller_id\":\"a\",\"token_sha256\":\"$H\",\"allowed_operations\":[\"read\"]}]" && {
  says no-tenant 'OSS_VERDICT_CREDENTIALS' "names the variable"; says no-tenant 'tenant_id' "names the missing field"; }
refuses no-caller OSS_VERDICT_CREDENTIALS="[{\"tenant_id\":\"t\",\"token_sha256\":\"$H\",\"allowed_operations\":[\"read\"]}]" && {
  says no-caller 'OSS_VERDICT_CREDENTIALS' "names the variable"; says no-caller 'caller_id' "names the missing field"; }
refuses ops-not-list OSS_VERDICT_CREDENTIALS="[{\"caller_id\":\"a\",\"tenant_id\":\"t\",\"token_sha256\":\"$H\",\"allowed_operations\":\"read\"}]" \
  && says ops-not-list 'OSS_VERDICT_CREDENTIALS' "names the variable"
# A token pasted as a whole entry is refused without being repeated.
PASTED=$(tok)
if refuses pasted-entry OSS_VERDICT_CREDENTIALS="[\"$PASTED\"]"; then
  says pasted-entry 'OSS_VERDICT_CREDENTIALS' "names the variable"
  printf '%s' "$OUT" | grep -qF "$(printf '%s' "$PASTED" | cut -c5-28)" && fail "pasted-entry: the message repeats the pasted token"
fi
finish
