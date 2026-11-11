#!/bin/sh
# `run --brief` keeps a check's output out of the way unless it failed, and
# a failed check's last lines are kept with its evidence. On SQLite stores.
# Project p, a git repository, no `parallel`: check noisy prints "line 1" to
# "line 200" and passes; check bad prints "bad 1" to "bad 120" and exits 1;
# check short prints "short 1" to "short 3" and exits 1 (it is behind an
# optional obligation).
#  - r0 `run` (no --brief, no -q), in environment e0: exit 1; stderr holds
#    "line 1", "line 200", "bad 1" and "bad 120" (every line, as before).
#  - r1 `run --brief`: exit 1; stderr holds no "line 1" and no "line 200"
#    (a passing check's output is not shown); it holds "bad 120" and
#    "bad 71" but not "bad 70" (the last 50 lines of a failed check), and a
#    line holding both "bad" and "70" (how many earlier lines were left
#    out); it holds "short 1", "short 2" and "short 3"; and it still holds
#    the progress lines (one holding "noisy" and "passed", one holding
#    "bad" and "failed"). stdout holds the verdict as without --brief
#    (the word REJECT).
#  - The evidence r1 stored: bad's observation has `output_tail`, text
#    holding "bad 120" and "bad 71" and no line "bad 70"; short's holds
#    "short 1"; noisy's has no `output_tail`. So has r0's (the tail is kept
#    with or without --brief).
#  - `show` for r1's files prints "bad 120" (stdout or stderr).
#  - OSS_VERDICT_BRIEF=1 `run`, in environment e2: as r1 (no "line 1",
#    "bad 120"). OSS_VERDICT_BRIEF=0 `run` in e3: "line 1" is shown.
#    OSS_VERDICT_BRIEF=maybe: exit 3 and no check runs.
#  - Project c: its one check prints "c 1" to "c 60" and exits 127 (it could
#    not run): `run --brief` exits 3 and stderr holds "c 60" and not "c 10".
. "$(dirname "$0")/../../lib/lib.sh"
L="$W/log"; : > "$L"
P="$W/p"; mkdir -p "$P"; echo 0 > "$P/f"
# count_to WORD N: a run text that prints "WORD 1" to "WORD N" (a script
# outside the judged files, so the contract needs no quoting).
count_to() {
  printf 'i=1; while [ $i -le %s ]; do echo "%s $i"; i=$((i + 1)); done\n' "$2" "$1" > "$W/count-$1.sh"
  printf 'sh %s' "$W/count-$1.sh"
}
{ checki noisy "echo noisy >> $L; $(count_to line 200)"
  checki bad "echo bad >> $L; $(count_to bad 120); exit 1"
  cat <<EOT
[[check]]
id = "short"
run = "echo short >> $L; $(count_to short 3); exit 1"

[[obligation]]
id = "short"
claim = "short passes"
falsifier = "short fails"
check = "short"
kind = "outcome"
origin = "maintainer_request"
mandatory = false

EOT
} | mk "$P" .oss-verdict/contract.toml main
commit "$P"
DB="$W/s.db"; ST="sqlite://$DB"
cli f "$OV" freeze --store "$ST" "$P"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze: exit $RC $(cerr f)"; exit 1; }
# has NAME TEXT / hasnt NAME TEXT: NAME's stderr has (not) TEXT, not as part
# of a longer word or number.
has() { grep -qE "(^|[^0-9a-z])$2([^0-9]|\$)" "$W/$1.err" || fail "$1: stderr does not hold \"$2\""; }
hasnt() { ! grep -qE "(^|[^0-9a-z])$2([^0-9]|\$)" "$W/$1.err" || fail "$1: stderr holds \"$2\""; }
# tail_of ENV OBLIGATION: the output_tail of that obligation's newest
# evidence in ENV ("None" without one).
tail_of() {
  python3 -I -c 'import json, sqlite3, sys
row = sqlite3.connect(sys.argv[1]).execute(
    "select observation from evidence where obligation_id = ? and environment_id = ? order by id desc limit 1",
    (sys.argv[3], sys.argv[2])).fetchone()
print("no-evidence" if row is None else json.loads(row[0]).get("output_tail"))' "$DB" "$1" "$2"
}
tails() {
  t=$(tail_of "$1" bad)
  case "$t" in *"bad 120"*) ;; *) fail "$1: bad's output_tail does not hold \"bad 120\": $(printf '%s' "$t" | head -c 120)" ;; esac
  case "$t" in *"bad 71"*) ;; *) fail "$1: bad's output_tail does not hold \"bad 71\"" ;; esac
  if printf '%s\n' "$t" | grep -qE '(^|[^0-9a-z])bad 70([^0-9]|$)'; then fail "$1: bad's output_tail holds \"bad 70\""; fi
  case "$(tail_of "$1" short)" in *"short 1"*) ;; *) fail "$1: short's output_tail does not hold \"short 1\"" ;; esac
  [ "$(tail_of "$1" noisy)" = None ] || fail "$1: noisy, which passed, has an output_tail"
}

cli r0 "$OV" run --store "$ST" --env e0 "$P"; want r0 1
has r0 'line 1'; has r0 'line 200'; has r0 'bad 1'; has r0 'bad 120'
tails e0

cli r1 "$OV" run --store "$ST" --env e1 --brief "$P"; want r1 1
hasnt r1 'line 1'; hasnt r1 'line 200'
has r1 'bad 120'; has r1 'bad 71'; hasnt r1 'bad 70'
grep 'bad' "$W/r1.err" | grep -vE 'bad [0-9]+$' | grep -qE '(^|[^0-9])70([^0-9]|$)' || fail "r1: no line says 70 lines of bad were left out"
has r1 'short 1'; has r1 'short 2'; has r1 'short 3'
grep 'noisy' "$W/r1.err" | grep -q 'passed' || fail "r1: no progress line says noisy passed"
grep 'bad' "$W/r1.err" | grep -q 'failed' || fail "r1: no progress line says bad failed"
grep -qi 'reject' "$W/r1.out" || fail "r1: stdout does not hold the verdict"
tails e1

cli s1 "$OV" show --store "$ST" --env e1 "$P"; want s1 1
cat "$W/s1.out" "$W/s1.err" | grep -q 'bad 120' || fail "show does not print the failed check's last lines"

cli r2 env OSS_VERDICT_BRIEF=1 "$OV" run --store "$ST" --env e2 "$P"; want r2 1
hasnt r2 'line 1'; has r2 'bad 120'
cli r3 env OSS_VERDICT_BRIEF=0 "$OV" run --store "$ST" --env e3 "$P"; want r3 1
has r3 'line 1'
: > "$L"
cli r4 env OSS_VERDICT_BRIEF=maybe "$OV" run --store "$ST" --env e4 "$P"; want r4 3
[ ! -s "$L" ] || fail "a check ran with OSS_VERDICT_BRIEF=maybe"

C="$W/c"; mkdir -p "$C"; echo 0 > "$C/f"
checki c "$(count_to c 60); exit 127" | mk "$C" .oss-verdict/contract.toml c; commit "$C"
cli cf "$OV" freeze --store "$ST" "$C"; want cf 0
cli c1 "$OV" run --store "$ST" --brief "$C"; want c1 3
has c1 'c 60'; hasnt c1 'c 10'
finish
