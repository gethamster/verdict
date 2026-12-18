#!/bin/sh
# A run in an environment the credential is not bound to is refused before
# any check runs or anything is written: exit 3, one line naming the
# environment and "Nothing was recorded.", whether the environment comes from
# --env or $OSS_VERDICT_ENV. In a bound environment it runs and accepts.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
AGENT=$(tok)
serve api OSS_VERDICT_CREDENTIALS="$(with "$(cred_env "agent-$R" "$T1" "$AGENT" "$ALL" '"agent"')")"
P="$W/p"; mkproj "$P" "sh $W/gated.sh"; touch "$GATE"
tcli "$AGENT" freeze freeze --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || fail "freeze with an environment-bound token: exit $RC $(cerr freeze)"
req GET "/v1/contracts/$T1/p/main/1" "$READER"; CID=$(jget "$B" 'd["id"]')
before=$(runs)
tcli "$AGENT" flag run --server "$URL" --tenant "$T1" --env ci-linux -q "$P"; refused3 flag 'ci-linux'
set +e; env OSS_VERDICT_TOKEN="$AGENT" OSS_VERDICT_ENV=ci-linux "$OV" run --server "$URL" --tenant "$T1" -q "$P" >"$W/envvar.out" 2>"$W/envvar.err"; RC=$?; set -e
refused3 envvar 'ci-linux'
[ "$(runs)" = "$before" ] || fail "the check ran before the refusal"
req GET "/v1/evidence?tenant=$T1&contract=$CID" "$READER"
[ "$ST" = 200 ] && [ "$(jget "$B" 'len(d)')" = 0 ] || fail "evidence was stored: $(head -c 200 "$B")"
tcli "$AGENT" agent run --server "$URL" --tenant "$T1" --env agent -q "$P"
[ "$RC" = 0 ] || fail "run in the bound environment: exit $RC $(cerr agent)"
finish
