#!/bin/sh
# `run` refuses a password on its command line, where any process on the
# machine (a check among them) can read it. The project's one check writes a
# marker outside the judged files. Nothing listens on 127.0.0.1:1.
# Refused: `run --store` with postgres://u:PW@…, postgresql://u:PW@…,
# postgres://u@…?password=PW and postgres://u@…?sslmode=disable&password=PW.
# Each exits 3 within 10 s, its stderr has `--store` and `password` (any
# case), PW is in neither stdout nor stderr, and the check did not run.
# Not refused, as on main: `run --store postgres://u@127.0.0.1:1/db` (no
# password) exits 4 (nothing answers) with no `password` on stderr;
# $OSS_VERDICT_STORE=postgres://u:PW@127.0.0.1:1/db with no flag exits 4 and
# PW is not printed. And `run --server http://u:PW@127.0.0.1:1` exits 3
# without printing PW, as on main. In none of these did the check run.
. "$(dirname "$0")/../../lib/lib.sh"
P="$W/p"
check c "touch $W/ran" | contract "$P"
commit "$P"
PW="secret-$R"

# outcome NAME WANT_RC [refused]: judge the run just made by cli NAME.
outcome() {
  oname=$1 want=$2
  out=$(cat "$W/$oname.out" "$W/$oname.err")
  echo "$oname: exit $RC in ${SECS}s: $(cerr "$oname")"
  [ "$RC" = "$want" ] || fail "$oname: exit $RC, want $want"
  case "$out" in *"$PW"*) fail "$oname: the password is printed" ;; esac
  [ ! -e "$W/ran" ] || { fail "$oname: the check ran"; rm -f "$W/ran"; }
  if [ "${3:-}" = refused ]; then
    grep -q -e '--store' "$W/$oname.err" || fail "$oname: stderr does not name --store"
    grep -qi 'password' "$W/$oname.err" || fail "$oname: stderr does not say password"
    python3 -I -c 'import sys; sys.exit(0 if float(sys.argv[1]) < 10 else 1)' "$SECS" \
      || fail "$oname: took ${SECS}s, want under 10 s"
  fi
}

n=0
for url in "postgres://u:$PW@127.0.0.1:1/db" "postgresql://u:$PW@127.0.0.1:1/db" \
  "postgres://u@127.0.0.1:1/db?password=$PW" "postgres://u@127.0.0.1:1/db?sslmode=disable&password=$PW"; do
  n=$((n + 1))
  cli "flag$n" "$OV" run --store "$url" "$P"
  outcome "flag$n" 3 refused
done

cli nopw "$OV" run --store "postgres://u@127.0.0.1:1/db" "$P"
outcome nopw 4
! grep -qi 'password' "$W/nopw.err" || fail "nopw: a --store URL without a password is refused for one"

cli envpw env OSS_VERDICT_STORE="postgres://u:$PW@127.0.0.1:1/db" "$OV" run "$P"
outcome envpw 4

cli server "$OV" run --server "http://u:$PW@127.0.0.1:1" "$P"
outcome server 3
finish
