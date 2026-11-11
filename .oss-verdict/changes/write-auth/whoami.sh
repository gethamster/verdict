#!/bin/sh
# GET /v1/whoami with a valid token needs no operation and returns the
# credential: caller_id, tenant_id, allowed_operations, and environments (the
# list, or null when unbound). Without a valid token it is a 401 with the
# envelope. It never returns the token.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
AGENT=$(tok); TRACER=$(tok)
serve api OSS_VERDICT_CREDENTIALS="$(with "$(cred_env "agent-$R" "$T1" "$AGENT" '"read","attempt:write"' '"agent","ci-linux"'),$(cred "tracer-$R" "$T2" "$TRACER" "$TRACES")")"
who() { # TOKEN CALLER TENANT OPS(json list) ENVS(json or null)
  req GET /v1/whoami "$1"
  [ "$ST" = 200 ] || { fail "whoami for $2: HTTP $ST $(head -c 200 "$B")"; return 0; }
  python3 -I -c 'import json, sys
d = json.load(open(sys.argv[1])); caller, tenant = sys.argv[2], sys.argv[3]
ops, envs = json.loads(sys.argv[4]), json.loads(sys.argv[5])
got_envs = d.get("environments")
ok = (d.get("caller_id") == caller and d.get("tenant_id") == tenant
      and sorted(d.get("allowed_operations") or []) == sorted(ops)
      and (got_envs is None if envs is None else sorted(got_envs or []) == sorted(envs)))
sys.exit(0 if ok else 1)' "$B" "$2" "$3" "$4" "$5" || fail "whoami for $2 is not its credential: $(head -c 300 "$B")"
  leaks "whoami for $2" "$1" "$B" "$B.head"
}
who "$ADMIN" "$ADMIN_ID" "$T1" "[$ALL]" null
who "$READER" "$READER_ID" "$T1" '["read"]' null
who "$NOREAD" "no-read-$R" "$T1" "[$WRITES]" null
who "$AGENT" "agent-$R" "$T1" '["read","attempt:write"]' '["agent","ci-linux"]'
who "$TRACER" "tracer-$R" "$T2" "[$TRACES]" null
req GET /v1/whoami -; wantst 401 "whoami with no token"
req GET /v1/whoami "$UNKNOWN"; wantst 401 "whoami with an unknown token"
req GET /v1/whoami "Authorization: Basic $(printf 'u:%s' "$ADMIN" | base64)"; wantst 401 "whoami with Basic credentials"
finish
