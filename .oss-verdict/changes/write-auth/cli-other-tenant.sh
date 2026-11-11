#!/bin/sh
# A token for another organization makes freeze, run, show, outcome and rate
# exit 3 with one line naming the organization the CLI sent and how to change
# it (--tenant or $OSS_VERDICT_TENANT); freeze and run also say "Nothing was
# recorded." and run no check. The same token works for its own organization.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
P="$W/p"; mkproj "$P" "sh $W/gated.sh" p-other; touch "$GATE"
tcli "$ADMIN" freeze freeze --server "$URL" --tenant "$T1" "$P"; [ "$RC" = 0 ] || { echo "FAIL: setup: freeze: $(cerr freeze)"; exit 1; }
org() { # NAME WRITES(yes/no)
  [ "$RC" = 3 ] || { fail "$1: exit $RC, want 3 $(cerr "$1")"; return 0; }
  oneline "$1"
  grep -qF -- "$T1" "$W/$1.err" || fail "$1: the line does not name the organization sent ($T1): $(cerr "$1")"
  grep -qE -- '--tenant|OSS_VERDICT_TENANT' "$W/$1.err" || fail "$1: the line does not say how to change it: $(cerr "$1")"
  [ "$2" = no ] || grep -qF "Nothing was recorded." "$W/$1.err" || fail "$1: the line does not say \"Nothing was recorded.\": $(cerr "$1")"
}
before=$(runs)
NEW="$W/new"; mkproj "$NEW" "true" p-new
tcli "$OTHER" o-freeze freeze --server "$URL" --tenant "$T1" "$NEW"; org o-freeze yes
tcli "$OTHER" o-run run --server "$URL" --tenant "$T1" --env "$ENVID" -q "$P"; org o-run yes
[ "$(runs)" = "$before" ] || fail "o-run: the check ran before the refusal"
tcli "$OTHER" o-show show --server "$URL" --tenant "$T1" --env "$ENVID" "$SP"; org o-show no
tcli "$OTHER" o-outcome outcome "$VID" clean --server "$URL" --tenant "$T1"; org o-outcome no
tcli "$OTHER" o-rate rate --server "$URL" --tenant "$T1"; org o-rate no
set +e; env OSS_VERDICT_TOKEN="$OTHER" OSS_VERDICT_TENANT="$T1" "$OV" show --server "$URL" --env "$ENVID" "$SP" >"$W/o-env.out" 2>"$W/o-env.err"; RC=$?; set -e
org o-env no
O2="$W/own"; mkproj "$O2" "true" p-own
tcli "$OTHER" own freeze --server "$URL" --tenant "$T2" "$O2"; [ "$RC" = 0 ] || fail "freeze in the token's own organization: exit $RC $(cerr own)"
finish
