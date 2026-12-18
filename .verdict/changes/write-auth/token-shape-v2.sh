#!/bin/sh
# Tokens start with ovt_ and are 32 to 4096 bytes in total,
# with no surrounding whitespace. The server answers 401 to any other token,
# even one whose hash is configured; 32- and 4096-byte ovt_ tokens work. The
# CLI refuses a malformed $OSS_VERDICT_TOKEN itself: exit 3, one line, no
# request sent. A 64-character pasted token in token_sha256 stops the server
# without being repeated.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
pad() { python3 -I -c 'import secrets,sys;n=int(sys.argv[2]);print(sys.argv[1]+secrets.token_hex(n)[:n])' "$1" "$2"; }
MIN=$(pad ovt_ 28); MAX=$(pad ovt_ 4092); SHORT=$(pad ovt_ 27); LONG=$(pad ovt_ 4093)
NOPRE=$(pad "" 52); DASH=$(pad ovt- 48); UPPER=$(pad OVT_ 48); SP40=$(pad ovt_ 40)
C="[$(cred "min-$R" "$T1" "$MIN" '"read"'),$(cred "max-$R" "$T1" "$MAX" '"read"'),$(cred "short-$R" "$T1" "$SHORT" '"read"'),$(cred "long-$R" "$T1" "$LONG" '"read"'),$(cred "nopre-$R" "$T1" "$NOPRE" '"read"'),$(cred "dash-$R" "$T1" "$DASH" '"read"'),$(cred "upper-$R" "$T1" "$UPPER" '"read"'),$(cred "spaced-$R" "$T1" " $SP40" '"read"')]"
serve api OSS_VERDICT_CREDENTIALS="$C"
P="/v1/metrics/boomerang-rate?tenant=$T1"
req GET "$P" "$MIN"; wantst 200 "a 32-byte ovt_ token"
req GET "$P" "$MAX"; wantst 200 "a 4096-byte ovt_ token"
req GET "$P" "$SHORT"; wantst 401 "a 31-byte ovt_ token"
req GET "$P" "$LONG"; wantst 401 "a 4097-byte ovt_ token"
req GET "$P" "$NOPRE"; wantst 401 "a 52-byte token without ovt_"
req GET "$P" "$DASH"; wantst 401 "a token starting ovt-"
req GET "$P" "$UPPER"; wantst 401 "a token starting OVT_"
req GET "$P" "Authorization: Bearer  $SP40"; wantst 401 "a token with leading whitespace"
tcli "$MIN" rate-min rate --server "$URL" --tenant "$T1"; [ "$RC" = 0 ] || fail "CLI with a 32-byte ovt_ token: exit $RC $(cerr rate-min)"
fake rec record 404
n=0
for t in "$SHORT" "$LONG" "$NOPRE" "$DASH" " $SP40" "$SP40 "; do
  n=$((n + 1))
  for cmd in rate freeze; do
    if [ $cmd = rate ]; then tcli "$t" "bad$n-$cmd" rate --server "$FURL" --tenant "$T1"
    else mkproj "$W/f$n" "true"; tcli "$t" "bad$n-$cmd" freeze --server "$FURL" --tenant "$T1" "$W/f$n"; fi
    [ "$RC" = 3 ] || fail "CLI $cmd with malformed token $n: exit $RC, want 3 $(cerr "bad$n-$cmd")"
    oneline "bad$n-$cmd"
  done
done
[ ! -s "$FREQ" ] || fail "the CLI sent requests with malformed tokens: $(sort -u "$FREQ" | tr '\n' ' ')"
PASTED=$(pad ovt_ 60)
if refuses pasted-64 OSS_VERDICT_CREDENTIALS="[{\"caller_id\":\"a-$R\",\"tenant_id\":\"$T1\",\"token_sha256\":\"$PASTED\",\"allowed_operations\":[\"read\"]}]"; then
  says pasted-64 'token_sha256|sha-?256' "names token_sha256"
  printf '%s' "$OUT" | grep -qF "$(printf '%s' "$PASTED" | cut -c5-28)" && fail "pasted-64: the message repeats the pasted token"
fi
finish
