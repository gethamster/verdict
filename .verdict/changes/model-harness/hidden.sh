#!/bin/sh
# The labels do not reach the checks. The project's check writes its whole
# environment as JSON outside the judged files. The run gets
# OSS_VERDICT_MODEL=secret-model-$R and OSS_VERDICT_HARNESS=secret-harness-$R
# beside KEEP_ME=kept; a second project's run gets the labels as flags,
# `--model flag-model-$R --harness flag-harness-$R`.
#  - Both runs exit 0 and record the labels on their attempts.
#  - Neither check's environment has a variable named OSS_VERDICT_MODEL or
#    OSS_VERDICT_HARNESS, any name starting with OSS_VERDICT_, or any value
#    holding one of the four labels; KEEP_ME is there in the first.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
# clean NAME: the environment dumped to $W/NAME.json holds none of it.
clean() {
  python3 -I - "$W/$1.json" "$R" <<'PY' || fail "$1: the check's environment holds a label"
import json, sys
env, r = json.load(open(sys.argv[1])), sys.argv[2]
own = sorted(k for k in env if k.startswith("OSS_VERDICT_"))
labels = ["secret-model-" + r, "secret-harness-" + r, "flag-model-" + r, "flag-harness-" + r]
leaked = sorted(k for k, v in env.items() if any(l in v for l in labels))
print("own variables: %s; values holding a label: %s" % (own, leaked))
sys.exit(1 if own or leaked else 0)
PY
}
project "$W/v" "python3 -I $DUMP $W/v.json"
cli v-f "$OV" freeze --store "sqlite://$W/v.db" "$W/v"; want v-f 0
cli v env OSS_VERDICT_MODEL="secret-model-$R" OSS_VERDICT_HARNESS="secret-harness-$R" KEEP_ME=kept \
  "$OV" run -q --store "sqlite://$W/v.db" "$W/v"; want v 0
[ -s "$W/v.json" ] || { echo "FAIL: setup: the check did not write its environment"; exit 1; }
same v "model='secret-model-$R' harness='secret-harness-$R' provider=None" "$(attempts "$W/v.db")"
clean v
same "v KEEP_ME" kept "$(field "$W/v.json" KEEP_ME)"

project "$W/g" "python3 -I $DUMP $W/g.json"
cli g-f "$OV" freeze --store "sqlite://$W/g.db" "$W/g"; want g-f 0
cli g "$OV" run -q --store "sqlite://$W/g.db" --model "flag-model-$R" --harness "flag-harness-$R" "$W/g"; want g 0
[ -s "$W/g.json" ] || { echo "FAIL: setup: the check did not write its environment"; exit 1; }
same g "model='flag-model-$R' harness='flag-harness-$R' provider=None" "$(attempts "$W/g.db")"
clean g
finish
