#!/bin/sh
# `show` in Markdown says what did the work, on one line, when the attempt
# behind the verdict says: a row `| Attempt | model `M`, harness `H` |` after
# the Verdict row, holding only what was recorded.
#  - a (SQLite): run with `--model "m|1" --harness h/2`. `show` exits 0 and
#    has exactly one Attempt line: | Attempt | model `m\|1`, harness `h/2` |
#    (the | of a label escaped, as in every table cell).
#  - b: run with `--model solo`: | Attempt | model `solo` |
#  - c: run with `--harness rig`: | Attempt | harness `rig` |
#  - a again, `show --format json`: the stored verdict record, with no label
#    in it; and `show --format in-toto` has none either.
#  - On the judged server (OSS_VERDICT_AUTH=none): freeze, `run --model sm
#    --harness sh`, then `show --server` prints the row too; and the labels
#    are reachable from `show --format json`: the second word of its
#    `runner_id` is the attempt's id, and GET /v1/attempts/local/ID returns
#    model_version "sm" and toolset_version "sh".
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
# row NAME: the Attempt lines of NAME's stdout.
row() { grep '^| Attempt |' "$W/$1.out" || true; }
# one NAME WANT ARGS...: a new project and store NAME run with ARGS, whose
# `show` has the one Attempt line WANT.
one() {
  on=$1; owant=$2; shift 2
  project "$W/$on"
  cli "$on-f" "$OV" freeze --store "sqlite://$W/$on.db" "$W/$on"; want "$on-f" 0
  cli "$on-r" "$OV" run -q --store "sqlite://$W/$on.db" "$@" "$W/$on"; want "$on-r" 0
  cli "$on-s" "$OV" show --store "sqlite://$W/$on.db" "$W/$on"; want "$on-s" 0
  same "$on" "$owant" "$(row "$on-s")"
  [ ! -s "$W/$on-s.err" ] || fail "$on: show wrote to stderr: $(cerr "$on-s")"
}
one a '| Attempt | model `m\|1`, harness `h/2` |' --model 'm|1' --harness h/2
one b '| Attempt | model `solo` |' --model solo
one c '| Attempt | harness `rig` |' --harness rig
# The row comes right after the Verdict row.
grep -A1 '^| Verdict |' "$W/a-s.out" | tail -n 1 | grep -q '^| Attempt |' || fail "a: the Attempt row is not after the Verdict row"
cli a-j "$OV" show --store "sqlite://$W/a.db" --format json "$W/a"; want a-j 0
same "a-j id" 1 "$(field "$W/a-j.out" id)"
grep -q 'h/2' "$W/a-j.out" && fail "a-j: the verdict record holds a label"
cli a-i "$OV" show --store "sqlite://$W/a.db" --format in-toto "$W/a"; want a-i 0
grep -q 'h/2' "$W/a-i.out" && fail "a-i: the Statement holds a label"

serve srv OSS_VERDICT_AUTH=none
project "$W/s"
cli s-f "$OV" freeze --server "$URL" "$W/s"; want s-f 0
cli s-r "$OV" run -q --server "$URL" --model sm --harness sh "$W/s"; want s-r 0
cli s-s "$OV" show --server "$URL" "$W/s"; want s-s 0
same s '| Attempt | model `sm`, harness `sh` |' "$(row s-s)"
cli s-j "$OV" show --server "$URL" --format json "$W/s"; want s-j 0
AID=$(field "$W/s-j.out" runner_id | cut -d' ' -f2)
case "$AID" in att-*) ;; *) fail "s-j: no attempt id in runner_id: $(field "$W/s-j.out" runner_id)" ;; esac
curl -s --max-time 30 -o "$W/att.json" "$URL/v1/attempts/local/$AID" || fail "the attempt could not be read"
same "the attempt's model_version" sm "$(field "$W/att.json" model_version)"
same "the attempt's toolset_version" sh "$(field "$W/att.json" toolset_version)"
finish
