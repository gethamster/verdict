#!/bin/sh
# `run --model NAME --harness NAME` records the labels on the attempt the run
# makes: the model as the attempt's model_version, the harness as its
# toolset_version. Each project is its own SQLite store with one attempt.
#  - a: `run --model "m one" --harness h/1`: exit 0; the attempt holds both.
#  - b: OSS_VERDICT_MODEL=vm OSS_VERDICT_HARNESS=vh, no flags: both from the
#    variables.
#  - c: the variables as in b, with `--model fm`: the flag wins for the
#    model, the variable still gives the harness.
#  - d: `--harness only`: the harness alone; the model is absent.
#  - e: both variables set but empty: as not given, both absent.
#  - g: a label of exactly 200 bytes with spaces around it is recorded, and
#    so is `--harness " padded "`: each without the spaces around it.
#  - h: `run --all --model am` on a project with a change contract: each
#    contract's attempt holds the label.
# No run sets model_provider.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/helpers.sh"
# judged NAME [VAR=VALUE...] -- [ARGS...]: a new project and store NAME,
# frozen, then run with these variables and arguments; exit 0.
judged() {
  jn=$1; shift
  jvars=""
  while [ "$1" != -- ]; do jvars="$jvars $1"; shift; done
  shift
  project "$W/$jn"
  cli "$jn-f" "$OV" freeze --store "sqlite://$W/$jn.db" "$W/$jn"; want "$jn-f" 0
  # $jvars is split into words on purpose (no value here holds a space).
  cli "$jn" env $jvars "$OV" run -q --store "sqlite://$W/$jn.db" "$@" "$W/$jn"; want "$jn" 0
}
judged a -- --model "m one" --harness h/1
same a "model='m one' harness='h/1' provider=None" "$(attempts "$W/a.db")"
judged b OSS_VERDICT_MODEL=vm OSS_VERDICT_HARNESS=vh --
same b "model='vm' harness='vh' provider=None" "$(attempts "$W/b.db")"
judged c OSS_VERDICT_MODEL=vm OSS_VERDICT_HARNESS=vh -- --model fm
same c "model='fm' harness='vh' provider=None" "$(attempts "$W/c.db")"
judged d -- --harness only
same d "model=None harness='only' provider=None" "$(attempts "$W/d.db")"
judged e OSS_VERDICT_MODEL= OSS_VERDICT_HARNESS= --
same e "model=None harness=None provider=None" "$(attempts "$W/e.db")"
LONG=$(python3 -I -c 'print("x" * 200)')
judged g -- --model "  $LONG " --harness " padded "
same g "model='$LONG' harness='padded' provider=None" "$(attempts "$W/g.db")"

project "$W/h"
check b true | mk "$W/h" .oss-verdict/changes/one/contract.toml one
recommit "$W/h" more
cli h-f "$OV" freeze --all --store "sqlite://$W/h.db" "$W/h"; want h-f 0
cli h "$OV" run -q --all --store "sqlite://$W/h.db" --model am "$W/h"; want h 0
same h "model='am' harness=None provider=None
model='am' harness=None provider=None" "$(attempts "$W/h.db")"
finish
