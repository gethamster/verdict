#!/bin/sh
# Two credentials with the same token_sha256 stop the server, with a message
# saying a hash is repeated, even when caller and tenant differ.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
T=$(tok)
refuses dup-same-tenant OSS_VERDICT_CREDENTIALS="[$(cred "a-$R" "$T1" "$T" '"read"'),$(cred "b-$R" "$T1" "$T" "$ALL")]" \
  && says dup-same-tenant 'duplicat|more than once|twice|repeat|same token|same hash|already' "says the hash is repeated"
refuses dup-two-tenants OSS_VERDICT_CREDENTIALS="[$(cred "a-$R" "$T1" "$(tok)" '"read"'),$(cred "b-$R" "$T1" "$T" '"read"'),$(cred "c-$R" "$T2" "$T" "$ALL")]" \
  && says dup-two-tenants 'duplicat|more than once|twice|repeat|same token|same hash|already' "says the hash is repeated"
finish
