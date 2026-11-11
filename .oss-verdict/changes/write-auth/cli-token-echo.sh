#!/bin/sh
# The CLI never prints the token, nor 24 characters of it, even when the
# service echoes the Authorization header back in an error's message and
# request_id: stand-in services answering 403, 400 and 500 that way to every
# request, for freeze, run, show, outcome and rate. None of them exits 0.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
P="$W/p"; mkproj "$P" "true"
for st in 403 400 500; do
  fake "echo$st" echo "$st"
  tcli "$ADMIN" "e$st-freeze" freeze --server "$FURL" --tenant "$T1" "$P"; [ "$RC" != 0 ] || fail "freeze against $st: exit 0"
  tcli "$ADMIN" "e$st-run" run --server "$FURL" --tenant "$T1" -q "$P"; [ "$RC" != 0 ] || fail "run against $st: exit 0"
  tcli "$ADMIN" "e$st-show" show --server "$FURL" --tenant "$T1" "$P"; [ "$RC" != 0 ] || fail "show against $st: exit 0"
  tcli "$ADMIN" "e$st-outcome" outcome 1 clean --server "$FURL" --tenant "$T1"; [ "$RC" != 0 ] || fail "outcome against $st: exit 0"
  tcli "$ADMIN" "e$st-rate" rate --server "$FURL" --tenant "$T1"; [ "$RC" != 0 ] || fail "rate against $st: exit 0"
  [ -s "$FREQ" ] || fail "setup: nothing reached the stand-in service answering $st"
done
leaks "the CLI's output" "$ADMIN" "$W"/e*.out "$W"/e*.err
finish
