#!/bin/sh
# Under OSS_VERDICT_AUTH=none, a write whose principal_issuer is oss-verdict
# (the issuer only an authenticated server records) is refused with 400 and
# the envelope, and nothing is stored; any other issuer is stored as before.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve open OSS_VERDICT_AUTH=none
P="$W/seed"; mkproj "$P" "true"
tcli - seed-freeze freeze --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || { echo "FAIL: setup: freeze: $(cerr seed-freeze)"; exit 1; }
tcli - seed-run run --server "$URL" --tenant "$T1" --env "$ENVID" -q --format json "$P"; [ "$RC" = 0 ] || { echo "FAIL: setup: run: $(cerr seed-run)"; exit 1; }
VID=$(jget "$W/seed-run.out" 'd["id"]'); CID=$(jget "$W/seed-run.out" 'd["contract_id"]')
req GET "/v1/evidence?tenant=$T1&contract=$CID" -; AID=$(jget "$B" 'd[0]["attempt_id"]')
req POST /v1/attempts - "$(attempt_at "att-ov-$R" "$ENVID" oss-verdict "ci-$R")"; wantst 400 "an attempt claiming issuer oss-verdict"
req GET "/v1/attempts/$T1/att-ov-$R" -; [ "$ST" = 404 ] || fail "the refused attempt was stored (HTTP $ST)"
req POST /v1/evidence - "$(evidence_at "$EVD" "$AID" "$ENVID" pass oss-verdict "ci-$R")"; wantst 400 "evidence claiming issuer oss-verdict"
req GET "/v1/evidence?tenant=$T1&contract=$CID" -; grep -qF "$EVD" "$B" && fail "the refused evidence was stored"
req POST /v1/verdicts - "$(verdict_body "$VDG" "$ENVID" oss-verdict "ci-$R")"; wantst 400 "a verdict claiming issuer oss-verdict"
req GET "/v1/verdicts/$T1/p/main/1/$VDG/$ENVID" -; [ "$ST" = 404 ] || fail "the refused verdict was stored (HTTP $ST)"
req POST /v1/outcomes - "$(outcome_body oss-verdict "ci-$R")"; wantst 400 "an outcome claiming issuer oss-verdict"
req GET "/v1/outcomes?tenant=$T1&verdict=$VID" -; [ "$(jget "$B" 'len(d)')" = 0 ] || fail "the refused outcome was stored"
req POST /v1/attempts - "$(attempt_at "att-ok-$R" "$ENVID" local "ci-$R")"; wantst 202 "an attempt with another issuer"
req POST /v1/outcomes - "$(outcome_body local "ci-$R")"; wantst 202 "an outcome with another issuer"
finish
