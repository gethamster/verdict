#!/bin/sh
# With a read-only token, freeze exits 3 (never 4) with one line naming
# contract:freeze and freezes nothing; run on unjudged files exits 3 naming
# the write operation it lacks and stores no evidence; outcome exits 3 naming
# outcome:write; show still works. Another organization's token exits 3 too.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
serve api OSS_VERDICT_CREDENTIALS="$CREDS"
seed
lacks() { # NAME REGEX
  [ "$RC" = 3 ] || { fail "$1: exit $RC, want 3 $(cerr "$1")"; return 0; }
  [ "$(grep -c . "$W/$1.err")" = 1 ] || fail "$1: stderr is not one line: $(cerr "$1")"
  grep -qE "$2" "$W/$1.err" || fail "$1: the line does not name the missing operation ($2): $(cerr "$1")"
}
NEW="$W/new"; mkproj "$NEW" "true" "p-new"
tcli "$READER" freeze freeze --server "$URL" --tenant "$T1" "$NEW"; lacks freeze 'contract:freeze'
req GET "/v1/contracts/$T1/p-new/main/1" "$READER"; [ "$ST" = 404 ] || fail "the read-only freeze was stored (HTTP $ST)"
# Frozen by the all-operations token, never run: run must write to judge it.
tcli "$ADMIN" freeze-admin freeze --server "$URL" --tenant "$T1" "$NEW"; [ "$RC" = 0 ] || fail "setup: freeze with the all-operations token: exit $RC $(cerr freeze-admin)"
tcli "$READER" run run --server "$URL" --tenant "$T1" --env "$ENVID" -q "$NEW"; lacks run 'attempt:write|evidence:write|verdict:issue'
req GET "/v1/contracts/$T1/p-new/main/1" "$READER"; NCID=$(jget "$B" 'd["id"]')
req GET "/v1/evidence?tenant=$T1&contract=$NCID" "$READER"
[ "$ST" = 200 ] && [ "$(jget "$B" 'len(d)')" = 0 ] || fail "the read-only run stored evidence (HTTP $ST $(head -c 200 "$B"))"
tcli "$READER" outcome outcome "$VID" clean --server "$URL" --tenant "$T1"; lacks outcome 'outcome:write'
tcli "$READER" show show --server "$URL" --tenant "$T1" --env "$ENVID" "$SP"; [ "$RC" = 0 ] || fail "show with the read-only token: exit $RC $(cerr show)"
tcli "$OTHER" show-other show --server "$URL" --tenant "$T1" --env "$ENVID" "$SP"
[ "$RC" = 3 ] || fail "show with another organization's token: exit $RC, want 3 $(cerr show-other)"
finish
