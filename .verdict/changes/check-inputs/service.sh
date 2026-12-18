#!/bin/sh
# Reuse works the same through a service. The judged server on a fresh
# SQLite store with one credential (every operation). reuse.sh's project p,
# frozen and run with --server:
#  - r1: exit 0; all three checks ran.
#  - `other` changed, r2: exit 0; only chk-rest ran; the service holds two
#    verdicts and six pieces of evidence, and chk-alpha's newest evidence
#    has `reused_from`.
#  - `show --checks` after a/x changes: chk-alpha `run`, chk-beta `reuse`,
#    chk-rest `run`; exit 2.
#  - a/x changed, r3 `run --no-reuse`: all three ran.
. "$(dirname "$0")/../../lib/lib.sh"
T=$(tok)
serve srv OSS_VERDICT_CREDENTIALS="[$(cred g t "$T" "$ALL")]"
DB="$W/srv.db"
L="$W/log"; OK="$W/ok"; touch "$OK"
P="$W/p"; mkdir -p "$P"; tree "$P"; three "$P" "$L" "$OK"; commit "$P"
ov() { name=$1; shift; cli "$name" env OSS_VERDICT_TOKEN="$T" "$OV" "$@"; }
ov f freeze --server "$URL" --tenant t "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }
step() {
  sname=$1 sexit=$2 sran=$3; shift 3
  : > "$L"
  ov "$sname" run -q --server "$URL" --tenant t "$@" "$P"
  echo "$sname: exit $RC, ran [$(ran "$L")]"
  [ "$RC" = "$sexit" ] || fail "$sname: exit $RC, want $sexit $(cerr "$sname")"
  [ "$(ran "$L")" = "$sran" ] || fail "$sname ran [$(ran "$L")], want [$sran]"
}
step r1 0 chk-alpha,chk-beta,chk-rest
echo 1 > "$P/other"; recommit "$P" other
step r2 0 chk-rest
[ "$(rows "$DB" verdicts)" = 2 ] || fail "after r2 the service holds $(rows "$DB" verdicts) verdicts, want 2"
[ "$(rows "$DB" evidence)" = 6 ] || fail "after r2 the service holds $(rows "$DB" evidence) pieces of evidence, want 6"
case "$(obs "$DB" chk-alpha reused_from)" in None|no-evidence|"") fail "r2: chk-alpha's evidence has no reused_from" ;; esac

echo 1 > "$P/a/x"; recommit "$P" ax
ov c show --server "$URL" --tenant t --checks "$P"; want c 2
for pair in "chk-alpha run" "chk-beta reuse" "chk-rest run"; do
  grep -qix "$pair" "$W/c.out" || fail "show --checks: no line \"$pair\": $(tr '\n' ';' < "$W/c.out")"
done
step r3 0 chk-alpha,chk-beta,chk-rest --no-reuse
finish
