#!/bin/sh
# A credential whose token_sha256 is the SHA-256 of the empty string stops the
# server, with a message saying so, wherever it sits in the list.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
GOOD=$(cred "a-$R" "$T1" "$(tok)" "$ALL")
refuses empty-sha-alone OSS_VERDICT_CREDENTIALS="[{\"caller_id\":\"b-$R\",\"tenant_id\":\"$T1\",\"token_sha256\":\"$EMPTY_SHA\",\"allowed_operations\":[\"read\"]}]" \
  && says empty-sha-alone 'empty' "says it is the empty string's hash"
refuses empty-sha-second OSS_VERDICT_CREDENTIALS="[$GOOD,{\"caller_id\":\"b-$R\",\"tenant_id\":\"$T1\",\"token_sha256\":\"$EMPTY_SHA\",\"allowed_operations\":[\"read\"]}]" \
  && says empty-sha-second 'empty' "says it is the empty string's hash"
finish
