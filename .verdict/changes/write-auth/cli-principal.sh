#!/bin/sh
# Records the CLI writes over --server carry the credential's caller_id as
# their principal, not the principal the CLI names itself (local,
# oss-verdict-cli): the attempt, the evidence, the verdict and the outcome.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
tcli "$ADMIN" outcome outcome "$VID" clean --server "$URL" --tenant "$T1"
[ "$RC" = 0 ] || fail "CLI outcome with an all-operations token: exit $RC $(cerr outcome)"
carries() { # WHAT FILE EXPR
  why=$(python3 -I -c 'import json, sys
d = json.load(open(sys.argv[1])); rec = eval(sys.argv[2]); caller = sys.argv[3]
iss, sub = str(rec.get("principal_issuer")), str(rec.get("principal_subject"))
print(f"issuer={iss!r} subject={sub!r}")
sys.exit(0 if caller in iss + "\n" + sub and sub != "oss-verdict-cli" and iss != "local" else 1)' "$2" "$3" "$ADMIN_ID") \
    || fail "$1: the principal is not the caller $ADMIN_ID: $why"
}
req GET "/v1/attempts/$T1/$AID" "$READER"; wantst 200 "reading the attempt"; carries "the attempt" "$B" d
req GET "/v1/evidence?tenant=$T1&contract=$CID" "$READER"; wantst 200 "listing evidence"; carries "the evidence" "$B" 'd[0]'
req GET "/v1/verdicts/$T1/p/main/1/$DIG/$ENVID" "$READER"; wantst 200 "reading the verdict"; carries "the verdict" "$B" d
req GET "/v1/outcomes?tenant=$T1&verdict=$VID" "$READER"; wantst 200 "listing outcomes"
[ "$(jget "$B" 'len(d)')" = 1 ] && carries "the outcome" "$B" 'd[0]' || fail "the CLI's outcome is not listed"
finish
