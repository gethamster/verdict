#!/bin/sh
# The run reads how long each check last took without listing every
# earlier run's evidence. Through proxy.py in front of the judged server
# (SQLite store, one token allowed every operation). Project h, with
# `parallel = true`: check a (no wait) and check b (2 s), one obligation
# each. It is run with --jobs 1 in environments e1, e2 and e3, on new files
# each time (a file n changed and committed before each run), so the
# contract holds six pieces of evidence for other files. Then, on new files
# again, the run in e4: exits 0, starts b before a (b took longest), and no
# reply it got holds more than two pieces of evidence (main at 6a88ad4 lists
# all six to read the times).
. "$(dirname "$0")/../../lib/lib.sh"
T=$(tok)
serve srv OSS_VERDICT_CREDENTIALS="[$(cred c t "$T" "$ALL")]"
proxy px "$URL"
L="$W/stamps"
H="$W/h"
{ check a "$(stamped a 0 "$L")"; check b "$(stamped b 2 "$L")"; } | contract "$H" h 'parallel = true'
echo 0 > "$H/n"; commit "$H"
cli f env OSS_VERDICT_TOKEN="$T" "$OV" freeze --server "$PURL" --tenant t "$H"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }
for i in 1 2 3 4; do
  echo "$i" > "$H/n"; git -C "$H" commit -qam "n $i"
  from=$(lines "$PLOG")
  cli "r$i" env OSS_VERDICT_TOKEN="$T" "$OV" run -q --server "$PURL" --tenant t --env "e$i" --jobs 1 "$H"
  got=$(starts "$L"); mv "$L" "$W/r$i.stamps"
  echo "e$i: exit $RC, started $got"
  [ "$RC" = 0 ] || { fail "e$i: exit $RC, want 0 $(cerr "r$i")"; continue; }
done
echo "e4's requests:"; requests "$PLOG" "$from" | sed 's/^/  /'
[ "$got" = b,a ] || fail "e4 started $got, want b,a (b took longest)"
most=$(requests "$PLOG" "$from" | awk 'BEGIN { m = 0 } $4 > m { m = $4 } END { print m }')
[ "$most" -le 2 ] || fail "a reply to e4 held $most pieces of evidence, want at most 2"
finish
