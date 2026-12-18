#!/bin/sh
# stdout is unchanged in every format: progress goes to stderr only, and
# nothing about it, the machine or waiting is added to what stdout prints.
# One fixed project (the same-record contract of the parallel-checks work,
# with no path that changes from run to run), judged with --store memory
# --env progress-golden. For each format (markdown, json, in-toto), three
# runs: without -q (progress shown), with -q, and without -q under --jobs 1.
# The contract does not say `parallel = true`, so every run runs its checks
# one at a time and checks wait in all three. Each run's stdout, with only
# the times, durations, attempt id and commit replaced (normalize.py), is
# byte for byte the golden file beside this script (golden.md, golden.json,
# golden.in-toto.json): what the CLI printed for the same run before
# progress was shown, plus only the fields later changes added to every
# verdict and observation (`jobs`, `output_tail` on a failed check that
# printed, and `revision`, `revises` and `redo_reason`).
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
P="$W/p"; mkdir -p "$P"
contract "$P" <<'EOF'
[[check]]
id = "slow-pass"
run = "sleep 1.5; echo slow-ok"
expect = "slow-ok"

[[check]]
id = "fast-fail"
run = "exit 3"

[[check]]
id = "mid-pass"
run = "sleep 0.5"

[[check]]
id = "no-expect"
run = "echo nope"
expect = "wanted"

[[obligation]]
id = "o1-slow"
claim = "slow-pass passes"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "o2-fast-fail"
claim = "fast-fail passes"
falsifier = "it fails"
check = "fast-fail"
mandatory = false

[[obligation]]
id = "o3-mid"
claim = "mid-pass passes"
falsifier = "it fails"
check = "mid-pass"

[[obligation]]
id = "o4-slow-again"
claim = "slow-pass passes, seen by a second obligation"
falsifier = "it fails"
check = "slow-pass"

[[obligation]]
id = "o5-no-expect"
claim = "no-expect prints what it should"
falsifier = "it does not"
check = "no-expect"
mandatory = false
EOF
commit "$P"
for f in markdown json in-toto; do
  case $f in markdown) ext=md ;; json) ext=json ;; in-toto) ext=in-toto.json ;; esac
  G="$HERE/golden.$ext"
  [ -s "$G" ] || { echo "FAIL: the golden stdout is missing: $G"; exit 1; }
  for how in shown quiet jobs-1; do
    case $how in
      shown) cli "$f-$how" "$OV" run --format "$f" --env progress-golden --store memory "$P" ;;
      quiet) cli "$f-$how" "$OV" run --format "$f" --env progress-golden --store memory -q "$P" ;;
      jobs-1) cli "$f-$how" "$OV" run --format "$f" --jobs 1 --env progress-golden --store memory "$P" ;;
    esac
    echo "$f, $how: exit $RC in ${SECS}s"
    [ "$RC" = 0 ] || fail "$f, $how: exit $RC, want 0 (accept) $(cerr "$f-$how")"
    python3 -I "$HERE/normalize.py" "$W/$f-$how.out" > "$W/$f-$how.norm"
    if ! cmp -s "$G" "$W/$f-$how.norm"; then
      fail "$f, $how: stdout differs from the golden file (< golden, > this run): $(diff "$G" "$W/$f-$how.norm" | head -c 900 | tr '\n' ' ')"
    fi
  done
done
finish
