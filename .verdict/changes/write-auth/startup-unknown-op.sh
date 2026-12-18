#!/bin/sh
# An operation outside read, contract:freeze, attempt:write, evidence:write,
# verdict:issue and outcome:write stops the server, with a message naming it.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
refuses unknown-op OSS_VERDICT_CREDENTIALS="[$(cred "a-$R" "$T1" "$(tok)" '"read","contract:delete"')]" \
  && says unknown-op 'contract:delete' "names the unknown operation"
refuses admin-op OSS_VERDICT_CREDENTIALS="[$(cred "a-$R" "$T1" "$(tok)" "$ALL"),$(cred "b-$R" "$T1" "$(tok)" '"admin"')]" \
  && says admin-op 'admin' "names the unknown operation"
refuses write-op OSS_VERDICT_CREDENTIALS="[$(cred "a-$R" "$T1" "$(tok)" '"write"')]" \
  && says write-op '"?write"?' "names the unknown operation"
finish
