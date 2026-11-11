# Shared setup for the artifact-digest scenarios. Sourced by each one, as
# `. "$(dirname "$0")/setup.sh"`; it adds to ../../lib/lib.sh, which builds
# the CLI and gives the scratch folder $W, what these scenarios share.
. "$(dirname "$0")/../../lib/lib.sh"

# mkcontract DIR RUN: DIR's contract, with one check running RUN; no
# repository.
mkcontract() {
  mkdir -p "$1/.oss-verdict"
  cat > "$1/.oss-verdict/contract.toml" <<TOML
project = "p"
thread = "main"
version = 1

[[check]]
id = "c"
run = "$2"

[[obligation]]
id = "o"
claim = "c passes"
falsifier = "c fails"
check = "c"
TOML
}
# mkproj DIR RUN: a git repository at DIR whose contract has one check
# running RUN. Nothing is committed yet.
mkproj() {
  mkcontract "$1" "$2"
  git -C "$1" init -q
}
# judge DIR: run the CLI under test on DIR with nothing kept; sets RC, OUT
# (the verdict as JSON) and DG (the artifact digest, or "").
judge() {
  set +e
  OUT=$("$OV" run --store memory --format json -q "$1" 2>"$W/err")
  RC=$?
  set -e
  DG=$(printf '%s' "$OUT" | grep -o '"artifact_digest": *"[^"]*"' | head -1 | cut -d'"' -f4)
  if [ "$RC" -le 2 ] && [ -z "$DG" ]; then echo "FAIL: a verdict without an artifact digest"; exit 1; fi
  echo "run $1: exit $RC ${DG:-no digest} $(head -c 300 "$W/err" | tr '\n' ' ')"
}
# gate DIR REPO: record a verdict for DIR in a kept store, then succeed when
# a gate's `show --commit HEAD REPO` finds that verdict (exit 0).
gate() {
  GSTORE="sqlite://$W/gate.db"
  "$OV" freeze --store "$GSTORE" "$1" >/dev/null 2>"$W/gerr" || { echo "freeze failed: $(head -c 300 "$W/gerr")"; return 9; }
  set +e
  "$OV" run --store "$GSTORE" -q "$1" >/dev/null 2>"$W/gerr"; GR=$?
  "$OV" show --store "$GSTORE" --commit HEAD "$2" >/dev/null 2>"$W/gerr2"; GS=$?
  set -e
  echo "gate: run exit $GR, show --commit HEAD $2: exit $GS $(head -c 300 "$W/gerr2" | tr '\n' ' ')"
  [ "$GR" = 0 ] && [ "$GS" = 0 ]
}
# limits: the limitations of the verdict judge last printed, joined by " | ".
limits() { printf '%s' "$OUT" | python3 -I -c 'import json,sys
try: print(" | ".join(json.load(sys.stdin).get("limitations") or []))
except Exception: print("")'; }
