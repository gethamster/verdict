#!/bin/sh
# `parallel` is part of what is frozen, and contracts without it freeze as
# before. T0 is a fixed contract (project flag, one check `true`) without
# `parallel`.
# (1) Frozen into a fresh SQLite store, T0 prints the digest main at 3632963
# prints for it (MAIN below); T0 with `parallel = false` after `version`
# prints the same digest; T0 with `parallel = true` prints another.
# (2) In a store where T0 is frozen as v1: freezing T0 with `parallel = true`
# (still v1) exits 3, saying it is already frozen with different content;
# `run` on it exits 3 and records nothing (no attempt or verdict).
# (3) `parallel = "yes"` and `parallel = 1` each make freeze exit 3 with
# `parallel` on stderr.
# (4) Against the judged oss-verdict-server with credentials, a contract
# with `parallel = true` and three checks of `sleep 1` freezes, `run --jobs
# 2` accepts, and `show --format in-toto` gives three pieces of evidence,
# each with `jobs` 2 in its observation.
. "$(dirname "$0")/../../lib/lib.sh"
MAIN=sha256:b33dd7cfef8c8d870ac0e86a38556531aa47680fde0139cd07bc65a86b90e6f7

# t0 DIR [TOP]: write T0 into DIR (with the top-level line TOP after
# `version`) and commit it.
t0() {
  mkdir -p "$1/.oss-verdict"
  {
    printf 'project = "flag"\nthread = "main"\nversion = 1\n'
    if [ -n "${2:-}" ]; then printf '%s\n' "$2"; fi
    cat <<'EOF'

[[check]]
id = "a"
run = "true"

[[obligation]]
id = "a"
claim = "a passes"
falsifier = "a fails"
check = "a"
kind = "outcome"
origin = "maintainer_request"
EOF
  } > "$1/.oss-verdict/contract.toml"
  commit "$1"
}
# digest NAME DIR: freeze DIR into a fresh store; sets DG to the digest it
# printed (or "exit N").
digest() {
  cli "$1" "$OV" freeze --store "sqlite://$W/$1.db" "$2"
  DG=$(grep -o 'sha256:[0-9a-f]*' "$W/$1.out" | head -1)
  [ "$RC" = 0 ] && [ -n "$DG" ] || DG="exit $RC: $(cerr "$1")"
}

t0 "$W/plain"; digest d-plain "$W/plain"; plain=$DG
t0 "$W/false" 'parallel = false'; digest d-false "$W/false"; false_=$DG
t0 "$W/true" 'parallel = true'; digest d-true "$W/true"; true_=$DG
echo "(1) digests: without $plain; parallel = false $false_; parallel = true $true_; main $MAIN"
[ "$plain" = "$MAIN" ] || fail "(1) T0 freezes to $plain, not main's $MAIN"
[ "$false_" = "$MAIN" ] || fail "(1) T0 with parallel = false freezes to $false_, not main's $MAIN"
case "$true_" in sha256:*) [ "$true_" != "$MAIN" ] || fail "(1) parallel = true freezes to the same digest as without it" ;;
  *) fail "(1) T0 with parallel = true does not freeze: $true_" ;; esac

# (2) parallel = true added to a frozen v1 without bumping version.
cli f2 "$OV" freeze --store "sqlite://$W/two.db" "$W/plain"
[ "$RC" = 0 ] || { echo "FAIL: setup: freeze T0: exit $RC $(cerr f2)"; exit 1; }
cli f2b "$OV" freeze --store "sqlite://$W/two.db" "$W/true"
echo "(2) freeze with parallel = true over v1: exit $RC: $(cerr f2b)"
[ "$RC" = 3 ] || fail "(2) freezing T0 with parallel = true over the frozen v1: exit $RC, want 3"
grep -qi 'already frozen' "$W/f2b.err" || fail "(2) freeze does not say v1 is already frozen with different content"
cli r2 "$OV" run --store "sqlite://$W/two.db" "$W/true"
echo "(2) run with parallel = true against v1: exit $RC: $(cerr r2)"
[ "$RC" = 3 ] || fail "(2) run on T0 with parallel = true against the frozen v1: exit $RC, want 3"
n=$(python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
print(sum(db.execute("select count(*) from " + t).fetchone()[0] for t in ("attempts", "verdicts")))' "$W/two.db")
[ "$n" = 0 ] || fail "(2) the run recorded $n attempts or verdicts"

# (3) not a boolean.
t0 "$W/yes" 'parallel = "yes"'; cli f3a "$OV" freeze --store "sqlite://$W/three.db" "$W/yes"
echo "(3) parallel = \"yes\": exit $RC: $(cerr f3a)"
[ "$RC" = 3 ] && grep -q 'parallel' "$W/f3a.err" || fail "(3) parallel = \"yes\": exit $RC, want 3 with parallel on stderr"
t0 "$W/one" 'parallel = 1'; cli f3b "$OV" freeze --store "sqlite://$W/three.db" "$W/one"
echo "(3) parallel = 1: exit $RC: $(cerr f3b)"
[ "$RC" = 3 ] && grep -q 'parallel' "$W/f3b.err" || fail "(3) parallel = 1: exit $RC, want 3 with parallel on stderr"

# (4) a server.
TEN="t-$R"; ADMIN=$(tok)
serve api OSS_VERDICT_CREDENTIALS="[$(cred "admin-$R" "$TEN" "$ADMIN" "$ALL")]"
P4="$W/srv"
{ check a "sleep 1"; check b "sleep 1"; check c "sleep 1"; } | contract "$P4" srv 'parallel = true'
commit "$P4"
cli f4 env OSS_VERDICT_TOKEN="$ADMIN" "$OV" freeze --server "$URL" --tenant "$TEN" "$P4"
echo "(4) freeze on the server: exit $RC: $(cerr f4)"
[ "$RC" = 0 ] || fail "(4) freezing a contract with parallel = true on the server: exit $RC, want 0"
cli r4 env OSS_VERDICT_TOKEN="$ADMIN" "$OV" run --server "$URL" --tenant "$TEN" --env srv --jobs 2 -q "$P4"
echo "(4) run --jobs 2 on the server: exit $RC"
[ "$RC" = 0 ] || fail "(4) run on the server: exit $RC, want 0 (accept) $(cerr r4)"
cli s4 env OSS_VERDICT_TOKEN="$ADMIN" "$OV" show --server "$URL" --tenant "$TEN" --env srv --format in-toto "$P4"
jobs=$(python3 -I -c 'import json, sys
d = json.load(open(sys.argv[1]))
print(sorted(e["observation"].get("jobs", -1) for e in d["predicate"]["evidence"]))' "$W/s4.out" 2>&1 || true)
echo "(4) show: exit $RC, evidence jobs $jobs"
[ "$jobs" = "[2, 2, 2]" ] || fail "(4) the server's evidence has jobs $jobs, want [2, 2, 2]"
finish
