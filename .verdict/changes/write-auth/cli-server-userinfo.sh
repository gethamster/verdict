#!/bin/sh
# The CLI refuses a server URL with userinfo, from --server or
# $OSS_VERDICT_SERVER: exit 3, one line, no request sent, and the password is
# not printed.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
fake rec record 404
HP=${FURL#http://}
P="$W/p"; mkproj "$P" "true"
n=0
for u in "http://ci:pw-$R@$HP" "http://ci@$HP" "http://:pw-$R@$HP"; do
  n=$((n + 1))
  for cmd in freeze run show rate; do
    c="u$n-$cmd"
    case $cmd in
      rate) tcli "$ADMIN" "$c" rate --server "$u" --tenant "$T1" ;;
      run) tcli "$ADMIN" "$c" run --server "$u" --tenant "$T1" -q "$P" ;;
      *) tcli "$ADMIN" "$c" "$cmd" --server "$u" --tenant "$T1" "$P" ;;
    esac
    [ "$RC" = 3 ] || fail "$cmd with userinfo URL $n: exit $RC, want 3 $(cerr "$c")"
    oneline "$c"
    if grep -qF "pw-$R" "$W/$c.out" "$W/$c.err"; then fail "$c: the password is printed"; fi
  done
done
set +e; env OSS_VERDICT_TOKEN="$ADMIN" OSS_VERDICT_SERVER="http://ci:pw-$R@$HP" "$OV" show --tenant "$T1" "$P" >"$W/envsrv.out" 2>"$W/envsrv.err"; RC=$?; set -e
[ "$RC" = 3 ] || fail "show with \$OSS_VERDICT_SERVER holding userinfo: exit $RC, want 3 $(cerr envsrv)"
oneline envsrv
if grep -qF "pw-$R" "$W/envsrv.out" "$W/envsrv.err"; then fail "envsrv: the password is printed"; fi
[ ! -s "$FREQ" ] || fail "the CLI sent requests to a URL with userinfo: $(sort -u "$FREQ" | tr '\n' ' ')"
finish
