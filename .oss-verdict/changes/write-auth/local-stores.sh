#!/bin/sh
# In-process stores never need or use a token: with no token, and with a
# malformed one set, the memory store, a sqlite:// file and the default local
# SQLite freeze, run, show, record outcomes and read the rate as before.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
P="$W/p"; mkproj "$P" "true"
ok() { [ "$RC" = 0 ] || fail "$1: exit $RC $(cerr "$1")"; }
for how in none short padded; do
  case "$how" in none) T=- ;; short) T=x ;; padded) T=" $(tok) " ;; esac
  S="sqlite://$W/$how.db"; HOME="$W/home-$how"; mkdir -p "$HOME"
  tcli "$T" "mem-$how" run --store memory -q "$P"; ok "mem-$how"
  tcli "$T" "sq-freeze-$how" freeze --store "$S" "$P"; ok "sq-freeze-$how"
  tcli "$T" "sq-run-$how" run --store "$S" -q --format json "$P"; ok "sq-run-$how"
  V=$(jget "$W/sq-run-$how.out" 'd["id"]')
  tcli "$T" "sq-show-$how" show --store "$S" "$P"; ok "sq-show-$how"
  tcli "$T" "sq-outcome-$how" outcome "$V" clean --store "$S"; ok "sq-outcome-$how"
  tcli "$T" "sq-rate-$how" rate --store "$S"; ok "sq-rate-$how"
  tcli "$T" "def-freeze-$how" freeze "$P"; ok "def-freeze-$how"
  tcli "$T" "def-run-$how" run -q "$P"; ok "def-run-$how"
  tcli "$T" "def-show-$how" show "$P"; ok "def-show-$how"
  [ -f "$HOME/Library/Application Support/oss-verdict/verdicts.db" ] || [ -f "$HOME/.local/share/oss-verdict/verdicts.db" ] \
    || fail "def-$how: no default local store was written"
done
finish
