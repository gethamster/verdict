#!/bin/sh
# show --issued-by CALLER (or $OSS_VERDICT_ISSUED_BY) exits 2 with "no verdict
# issued by CALLER for these files" unless the stored verdict's principal is
# issuer oss-verdict and subject CALLER, which is what an authenticated server
# records. It finds the caller's verdict for the files and for --commit HEAD,
# and never matches a verdict made in an in-process store.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
req GET "/v1/verdicts/$T1/p/main/1/$DIG/$ENVID" "$READER"
[ "$(jget "$B" '(d["principal_issuer"], d["principal_subject"])')" = "('oss-verdict', '$ADMIN_ID')" ] \
  || fail "the verdict's principal is not issuer oss-verdict, subject $ADMIN_ID: $(jget "$B" '(d.get("principal_issuer"), d.get("principal_subject"))')"
S="--server $URL --tenant $T1 --env $ENVID"
tcli "$READER" by-ci show $S --issued-by "$ADMIN_ID" "$SP"; [ "$RC" = 0 ] || fail "show --issued-by the caller: exit $RC $(cerr by-ci)"
tcli "$READER" by-other show $S --issued-by "agent-$R" "$SP"
[ "$RC" = 2 ] || fail "show --issued-by another caller: exit $RC, want 2 $(cerr by-other)"
grep -qF "no verdict issued by agent-$R for these files" "$W/by-other.err" || fail "by-other: stderr does not say \"no verdict issued by agent-$R for these files\": $(cerr by-other)"
tcli "$READER" commit-ci show $S --commit HEAD --issued-by "$ADMIN_ID" "$SP"; [ "$RC" = 0 ] || fail "show --commit HEAD --issued-by the caller: exit $RC $(cerr commit-ci)"
tcli "$READER" commit-other show $S --commit HEAD --issued-by "agent-$R" "$SP"; [ "$RC" = 2 ] || fail "show --commit HEAD --issued-by another caller: exit $RC, want 2 $(cerr commit-other)"
for who in "$ADMIN_ID:0" "agent-$R:2"; do
  set +e; env OSS_VERDICT_TOKEN="$READER" OSS_VERDICT_ISSUED_BY="${who%:*}" "$OV" show $S "$SP" >"$W/env.out" 2>"$W/env.err"; RC=$?; set -e
  [ "$RC" = "${who##*:}" ] || fail "show with \$OSS_VERDICT_ISSUED_BY=${who%:*}: exit $RC, want ${who##*:} $(cerr env)"
done
L="sqlite://$W/local.db"; LP="$W/local"; mkproj "$LP" "true"
tcli - l-freeze freeze --store "$L" "$LP"; tcli - l-run run --store "$L" -q "$LP"
[ "$RC" = 0 ] || fail "setup: a local run: exit $RC $(cerr l-run)"
tcli - l-show show --store "$L" --issued-by oss-verdict-cli "$LP"; [ "$RC" = 2 ] || fail "a local verdict matched --issued-by oss-verdict-cli: exit $RC, want 2"
tcli - l-show2 show --store "$L" --issued-by local "$LP"; [ "$RC" = 2 ] || fail "a local verdict matched --issued-by local: exit $RC, want 2"
finish
