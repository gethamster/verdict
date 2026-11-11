#!/bin/sh
# A write that names a principal of its own is refused (4xx, nothing stored)
# or recorded with the credential's caller_id, never with the principal it
# named: attempts, evidence, verdicts and outcomes alike.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
FI="forged-issuer-$R"; FS="forged-subject-$R"
# principal WHAT JSON: the stored record names the caller and not the forgery.
principal() {
  why=$(python3 -I -c 'import json, sys
rec, caller, fi, fs = json.loads(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
iss, sub = str(rec.get("principal_issuer")), str(rec.get("principal_subject"))
print(f"issuer={iss!r} subject={sub!r}")
sys.exit(0 if caller in iss + "\n" + sub and fi not in iss + sub and fs not in iss + sub else 1)' "$2" "$ADMIN_ID" "$FI" "$FS") \
    || fail "$1 was stored with a principal the request chose, or without the caller $ADMIN_ID: $why"
}
# refused WHAT: the write was refused as a client error.
refused() { case "$ST" in 400|403|422) echo "$1: refused with $ST" ;; *) fail "$1: HTTP $ST is neither stored (2xx) nor a refusal (400/403/422): $(head -c 200 "$B")" ;; esac; }

req POST /v1/attempts "$ADMIN" "$(attempt_body "$RAWA" "$FI" "$FS")"
case "$ST" in
  2*) req GET "/v1/attempts/$T1/$RAWA" "$READER"; principal "the attempt" "$(cat "$B")" ;;
  *) refused "the attempt"; req GET "/v1/attempts/$T1/$RAWA" "$READER"; [ "$ST" = 404 ] || fail "the refused attempt was stored" ;;
esac
req POST /v1/evidence "$ADMIN" "$(evidence_body "$EVD" "$FI" "$FS")"
S=$ST; req GET "/v1/evidence?tenant=$T1&contract=$CID" "$READER"
ROW=$(jget "$B" "[r for r in d if r['artifact_digest']=='$EVD']")
case "$S" in
  2*) [ "$ROW" != "[]" ] || fail "the evidence was accepted but is not listed"
      principal "the evidence" "$(jget "$B" "[r for r in d if r['artifact_digest']=='$EVD'][0]")" ;;
  *) ST=$S; refused "the evidence"; [ "$ROW" = "[]" ] || fail "the refused evidence was stored" ;;
esac
req POST /v1/verdicts "$ADMIN" "$(verdict_body "$VDG" forged-env "$FI" "$FS")"
case "$ST" in
  2*) req GET "/v1/verdicts/$T1/p/main/1/$VDG/forged-env" "$READER"; principal "the verdict" "$(cat "$B")" ;;
  *) refused "the verdict"; req GET "/v1/verdicts/$T1/p/main/1/$VDG/forged-env" "$READER"; [ "$ST" = 404 ] || fail "the refused verdict was stored" ;;
esac
req POST /v1/outcomes "$ADMIN" "$(outcome_body "$FI" "$FS")"
S=$ST; req GET "/v1/outcomes?tenant=$T1&verdict=$VID" "$READER"
case "$S" in
  2*) [ "$(jget "$B" 'len(d)')" = 1 ] || fail "the outcome was accepted but is not listed"
      principal "the outcome" "$(jget "$B" 'd[0]')" ;;
  *) ST=$S; refused "the outcome"; [ "$(jget "$B" 'len(d)')" = 0 ] || fail "the refused outcome was stored" ;;
esac
finish
