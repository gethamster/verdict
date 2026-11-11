# Shared setup for the change contracts' scenarios. Sourced by each one as
# `. "$(dirname "$0")/../../lib/lib.sh"`, from .oss-verdict/changes/<thread>/.
# It finds the repository from the scenario's own path, builds its CLI and
# server there (into cargo's target/), then drives them on scenario projects
# in a fresh scratch folder under $TMPDIR (else /tmp), outside the judged
# files, which is removed when the scenario exits. Nothing else is written
# into the repository.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../.." && pwd)
LIB="$ROOT/.oss-verdict/lib"
cd "$ROOT"
OV="$ROOT/target/debug/oss-verdict"
SRV="$ROOT/target/debug/oss-verdict-server"
# Built before HOME changes below, so cargo and rustup find their own folders.
cargo build -q -p oss-verdict-cli -p oss-verdict-server >/dev/null 2>&1 \
  || { echo "FAIL: the CLI or the server does not build"; exit 1; }
# The first start of a new binary can be slow (the OS scans it); not timed.
"$OV" --version >/dev/null 2>&1 || true
REAL_HOME=$HOME
SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/oss-verdict-scenario-XXXXXX")
# The same folder with links resolved, as git and the CLI name it.
W=$(cd "$SCRATCH" && pwd -P)
export GIT_CEILING_DIRECTORIES="$W" GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$W/gitconfig" HOME="$W/home"
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE DATABASE_URL RUST_LOG || true
# Every OSS_VERDICT_* variable of the caller's environment is dropped, so
# each scenario sets exactly the ones it is about.
for v in $(env | sed -n 's/^\(OSS_VERDICT_[A-Za-z0-9_]*\)=.*/\1/p'); do unset "$v"; done
mkdir -p "$HOME"
: > "$GIT_CONFIG_GLOBAL"
git config --global user.name t
git config --global user.email t@example.com
git config --global init.defaultBranch main

FAILED=0
fail() { echo "FAIL: $*"; FAILED=1; }
finish() { if [ "$FAILED" = 0 ]; then echo "PASS"; else exit 1; fi; }

# On exit: the servers and proxies this scenario started are stopped, the
# containers it started are removed by their names, and its scratch folder
# is deleted.
SPIDS=""
CTRS=""
trap 'for p in $SPIDS; do kill "$p" 2>/dev/null || true; done; for c in $CTRS; do docker rm -f "$c" >/dev/null 2>&1 || true; done; rm -rf "$SCRATCH"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

hex() { od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'; }
R=$(hex 4)

# contract DIR [PROJECT [TOP]]: DIR/.oss-verdict/contract.toml for PROJECT
# (p by default), with the top-level line TOP (e.g. `parallel = true`) after
# `version` when given, its checks and obligations read from stdin.
contract() {
  mkdir -p "$1/.oss-verdict"
  { printf 'project = "%s"\nthread = "main"\nversion = 1\n' "${2:-p}"
    if [ -n "${3:-}" ]; then printf '%s\n' "$3"; fi
    printf '\n'; cat; } > "$1/.oss-verdict/contract.toml"
}
# mk DIR FILE THREAD [TOP]: write contract FILE (relative to DIR) for project
# p and THREAD, version $VERSION (1 by default), with the top-level line TOP
# if given, its checks and obligations read from stdin.
mk() {
  mkdir -p "$(dirname "$1/$2")"
  { printf 'project = "p"\nthread = "%s"\nversion = %s\n' "$3" "${VERSION:-1}"
    if [ -n "${4:-}" ]; then printf '%s\n' "$4"; fi
    printf '\n'; cat; } > "$1/$2"
}
# check ID RUN: one check and one mandatory obligation on it.
check() {
  cat <<EOF
[[check]]
id = "$1"
run = "$2"

[[obligation]]
id = "$1"
claim = "$1 passes"
falsifier = "$1 fails"
check = "$1"
kind = "outcome"
origin = "maintainer_request"

EOF
}
# checkf ID RUN FILES: like check, with `files = FILES` (a TOML array) on the check.
checkf() {
  cat <<EOF
[[check]]
id = "$1"
run = "$2"
files = $3

[[obligation]]
id = "$1"
claim = "$1 passes"
falsifier = "$1 fails"
check = "$1"
kind = "outcome"
origin = "maintainer_request"

EOF
}
# checki ID RUN [INPUTS]: like check, with `inputs = INPUTS` (a TOML array)
# on the check when INPUTS is given.
checki() {
  printf '[[check]]\nid = "%s"\nrun = "%s"\n' "$1" "$2"
  if [ -n "${3:-}" ]; then printf 'inputs = %s\n' "$3"; fi
  cat <<EOF

[[obligation]]
id = "$1"
claim = "$1 passes"
falsifier = "$1 fails"
check = "$1"
kind = "outcome"
origin = "maintainer_request"

EOF
}
# simple DIR [PROJECT]: a contract with the single check `true`.
simple() { check a "true" | contract "$1" "${2:-p}"; }
# three DIR LOG OK [VERSION]: the standing contract of project p in DIR:
# chk-alpha (inputs ["a"]), chk-beta (inputs ["b/y"], passes only while the
# file OK exists) and chk-rest (no inputs). Each appends its id to LOG.
three() {
  { checki chk-alpha "echo chk-alpha >> $2" '["a"]'
    checki chk-beta "echo chk-beta >> $2; test -e $3" '["b/y"]'
    checki chk-rest "echo chk-rest >> $2"
  } | VERSION=${4:-1} mk "$1" .oss-verdict/contract.toml main
}
# tree DIR: the files the reuse scenarios change.
tree() {
  mkdir -p "$1/a/sub" "$1/ab" "$1/b"
  for f in a/x a/sub/z ab/x b/y other; do echo 0 > "$1/$f"; done
}
# commit DIR: make DIR a repository with everything in it committed.
commit() { git -C "$1" init -q; git -C "$1" add -A; git -C "$1" commit -qm c; }
# recommit DIR MESSAGE: commit everything that changed in DIR.
recommit() { git -C "$1" add -A; git -C "$1" commit -qm "$2"; }
# cli NAME [--lock] CMD...: run CMD (the CLI under test, possibly behind
# env) with stdout in $W/NAME.out and stderr in $W/NAME.err, stopped after
# 300 s. Sets RC and SECS (wall seconds). --lock holds the timing lock while
# it runs (see run.py).
cli() {
  cname=$1; shift
  clock=""
  if [ "$1" = --lock ]; then clock="--lock timing"; shift; fi
  set +e
  # $clock is split into words on purpose.
  python3 -I "$LIB/run.py" $clock --limit 300 --out "$W/$cname.out" --err "$W/$cname.err" \
    --time "$W/$cname.time" -- "$@"
  RC=$?
  set -e
  SECS=$(cat "$W/$cname.time" 2>/dev/null || echo 9999)
}
# cerr NAME: the start of NAME's stderr, on one line.
cerr() { head -c 600 "$W/$1.err" | tr '\n' ' '; }
# want NAME EXIT: the command cli NAME just ran exited EXIT.
want() { [ "$RC" = "$2" ] || fail "$1: exit $RC, want $2 $(cerr "$1")"; }
# lines FILE: how many lines FILE holds.
lines() { wc -l < "$1" | tr -d ' '; }
# ran LOG: the checks LOG names, sorted, comma-separated ("" when none).
ran() { LC_ALL=C sort "$1" | tr '\n' ',' | sed 's/,$//'; }

# A check that writes its whole environment, as JSON, to FILE (outside the
# judged files): `python3 -I $DUMP FILE`.
DUMP="$W/dump-env.py"
cat > "$DUMP" <<'PY'
import json, os, sys
with open(sys.argv[1], "w") as f:
    json.dump(dict(os.environ), f)
PY

# default_jobs: how many checks a run allows at once here by default: the
# CPUs this process may use, but no more than one per 2 GiB of physical
# memory, and at least 1.
default_jobs() {
  python3 -I -c 'import os
try:
    cpus = len(os.sched_getaffinity(0))
except AttributeError:
    cpus = os.cpu_count() or 1
mem = os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE")
print(max(1, min(cpus, mem // (2 << 30))))'
}

# The server: a fresh SQLite store, every log level on; sets URL and LOG.
free_port() { python3 -I -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])'; }
sha() { printf '%s' "$1" | shasum -a 256 | cut -d' ' -f1; }
tok() { printf 'ovt_%s' "$(hex 24)"; }
ALL='"read","contract:freeze","attempt:write","evidence:write","verdict:issue","outcome:write"'
# cred CALLER TENANT TOKEN OPS: one OSS_VERDICT_CREDENTIALS entry.
cred() { printf '{"caller_id":"%s","tenant_id":"%s","token_sha256":"%s","allowed_operations":[%s]}' "$1" "$2" "$(sha "$3")" "$4"; }
# serve_with NAME BINARY STORE_URL [VAR=VALUE...]: start BINARY as the server
# on STORE_URL with these settings; sets URL, LOG and SPID. Exits 1 (FAIL)
# when it exits or does not answer within 30 s.
serve_with() {
  sname=$1; sbin=$2; sstore=$3; shift 3
  PORT=$(free_port); URL="http://127.0.0.1:$PORT"; LOG="$W/$sname.log"
  env DATABASE_URL="$sstore" OSS_VERDICT_ADDR="127.0.0.1:$PORT" RUST_LOG=trace "$@" "$sbin" >"$LOG" 2>&1 &
  SPID=$!; SPIDS="$SPIDS $SPID"
  i=0
  while [ $i -lt 300 ]; do
    kill -0 "$SPID" 2>/dev/null || break
    curl -s -o /dev/null --max-time 2 "$URL/health" && return 0
    sleep 0.1; i=$((i + 1))
  done
  echo "FAIL: setup: the server $sname did not start: $(tail -c 600 "$LOG" | tr '\n' ' ')"; exit 1
}
# serve NAME [VAR=VALUE...]: start the server under test on a fresh SQLite
# store, $W/NAME.db, with these settings.
serve() { sn=$1; shift; serve_with "$sn" "$SRV" "sqlite://$W/$sn.db" "$@"; }

# stamped ID SECS LOG: the run of a check that appends "ID start T" to LOG,
# sleeps SECS, then appends "ID end T" (T in seconds since the epoch).
stamped() { printf 'sh %s %s %s %s' "$LIB/stamp.sh" "$1" "$2" "$3"; }
# peak LOG: the most checks that ran at once by LOG's stamps, or "bad: ..."
# when a check did not log exactly one start and one end.
peak() { python3 -I "$LIB/peak.py" "$1"; }
# starts LOG: the checks of LOG's stamps in the order they started,
# comma-separated.
starts() {
  python3 -I -c 'import sys
rows = [l.split() for l in open(sys.argv[1])]
print(",".join(c for c, e, t in sorted((r for r in rows if r[1] == "start"), key=lambda r: float(r[2]))))' "$1"
}

# proxy NAME UPSTREAM: start proxy.py in front of UPSTREAM; sets PURL and
# PLOG (one JSON line per request: method, path, status, evidence rows in
# the response).
proxy() {
  pname=$1; PLOG="$W/$pname.jsonl"; pport="$W/$pname.port"
  python3 -I "$LIB/proxy.py" --upstream "$2" --log "$PLOG" --port-file "$pport" >"$W/$pname.out" 2>&1 &
  SPIDS="$SPIDS $!"
  i=0
  while [ $i -lt 100 ] && [ ! -s "$pport" ]; do sleep 0.1; i=$((i + 1)); done
  [ -s "$pport" ] || { echo "FAIL: setup: the proxy did not start: $(cat "$W/$pname.out")"; exit 1; }
  PURL="http://127.0.0.1:$(cat "$pport")"
  : >> "$PLOG"
}
# requests LOG FROM [METHOD]: the requests LOG holds after its first FROM
# lines (all methods, or only METHOD), one "METHOD PATH STATUS ROWS" each.
requests() {
  python3 -I -c 'import json, sys
for line in open(sys.argv[1]).readlines()[int(sys.argv[2]):]:
    r = json.loads(line)
    if len(sys.argv) < 4 or r["method"] == sys.argv[3]:
        print(r["method"], r["path"], r["status"], r["evidence_rows"])' "$@"
}

# pg_up NAME: start a throwaway Postgres 17 (trust auth, local port only) in
# a container named for this run, removed when the scenario exits; sets PG
# (the container) and PGURL. Exits 127 when Docker or the image is missing.
pg_up() {
  docker info >/dev/null 2>&1 || { echo "could not run: Docker is not running"; exit 127; }
  docker image inspect postgres:17 >/dev/null 2>&1 || { echo "could not run: no postgres:17 image"; exit 127; }
  PG="oss-verdict-scenario-$1-$R"
  CTRS="$CTRS $PG"
  docker run -d --rm --name "$PG" -e POSTGRES_HOST_AUTH_METHOD=trust -p 127.0.0.1::5432 postgres:17 >/dev/null \
    || { echo "could not run: docker run postgres:17 failed"; exit 127; }
  i=0
  until docker exec "$PG" pg_isready -q -h 127.0.0.1 -U postgres 2>/dev/null; do
    i=$((i + 1)); [ $i -lt 300 ] || { echo "could not run: Postgres did not start"; exit 127; }
    sleep 0.2
  done
  PGURL="postgres://postgres@$(docker port "$PG" 5432/tcp | head -n 1)/postgres"
}

# count STORE TABLE ENV: how many rows of TABLE (attempts, evidence or
# verdicts) are for environment ENV, in STORE: a SQLite file, or pg:CONTAINER.
count() {
  case "$1" in
    pg:*) docker exec "${1#pg:}" psql -qtAX -U postgres -c "select count(*) from oss_verdict.$2 where environment_id = '$3'" ;;
    *) python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
print(db.execute("select count(*) from %s where environment_id = ?" % sys.argv[2], (sys.argv[3],)).fetchone()[0])' "$1" "$2" "$3" ;;
  esac
}
# recorded STORE ENV: "A attempts, E evidence, V verdicts" for ENV in STORE.
recorded() { echo "$(count "$1" attempts "$2") attempts, $(count "$1" evidence "$2") evidence, $(count "$1" verdicts "$2") verdicts"; }
# rows DB TABLE: how many rows TABLE holds in the SQLite store DB.
rows() { python3 -I -c 'import sqlite3, sys
print(sqlite3.connect(sys.argv[1]).execute("select count(*) from %s" % sys.argv[2]).fetchone()[0])' "$1" "$2"; }
# verdicts DB: how many verdicts the SQLite store DB holds.
verdicts() { rows "$1" verdicts; }
# obs DB OBLIGATION KEY: KEY of the observation of the newest evidence DB
# holds for OBLIGATION ("None" when the observation has no such key); and
# with KEY `id`, that evidence's id.
obs() {
  python3 -I -c 'import json, sqlite3, sys
row = sqlite3.connect(sys.argv[1]).execute(
    "select id, observation from evidence where obligation_id = ? order by id desc limit 1", (sys.argv[2],)).fetchone()
if row is None:
    print("no-evidence")
elif sys.argv[3] == "id":
    print(row[0])
else:
    print(json.loads(row[1]).get(sys.argv[3]))' "$1" "$2" "$3"
}
# field FILE KEY: the first value of KEY anywhere in the JSON in FILE
# ("None" without one, "not-json" when FILE is not JSON).
field() {
  python3 -I -c 'import json, sys
def find(v, k):
    if isinstance(v, dict):
        if k in v:
            return v[k]
        v = list(v.values())
    if isinstance(v, list):
        for x in v:
            r = find(x, k)
            if r is not None:
                return r
try:
    print(find(json.load(open(sys.argv[1])), sys.argv[2]))
except ValueError:
    print("not-json")' "$1" "$2"
}
# frozen NAME: the contract digest the freeze run as cli NAME printed.
frozen() { grep -o 'sha256:[0-9a-f]*' "$W/$1.out" | head -n 1; }
# dig BIN DIR [ARGS...]: the artifact digest BIN gives DIR's files, from
# `run -q --store memory --format json`, or "exit N: ..." when the run did
# not print one.
dig() {
  dbin=$1 ddir=$2; shift 2
  set +e
  out=$("$dbin" run -q --store memory --format json "$@" "$ddir" 2>"$W/dig.err")
  drc=$?
  set -e
  printf '%s' "$out" | python3 -I -c 'import json, sys
try:
    print(json.load(sys.stdin)["artifact_digest"])
except Exception:
    print("exit %s: %s" % (sys.argv[1], open(sys.argv[2]).read()[:300].replace("\n", " ")))' "$drc" "$W/dig.err"
}

# old_build COMMIT: the release CLI and server of COMMIT, an earlier commit
# of this repository, for the scenarios that need an earlier build's
# behaviour. Sets OLDCLI and OLDSRV. They are built once from the
# repository's own history (git archive, cargo build --release) into
# oss-verdict-scenarios/COMMIT/ under $XDG_CACHE_HOME (else ~/.cache),
# outside the repository, and reused from there. Exits 127 when COMMIT is
# not in this clone's history or does not build here.
old_build() {
  ocommit=$(git -C "$ROOT" rev-parse --verify -q "$1^{commit}" 2>/dev/null) \
    || { echo "could not run: commit $1 is not in this clone's history"; exit 127; }
  ocache="${XDG_CACHE_HOME:-$REAL_HOME/.cache}/oss-verdict-scenarios"
  OLDCLI="$ocache/$ocommit/oss-verdict"; OLDSRV="$ocache/$ocommit/oss-verdict-server"
  if [ -x "$OLDCLI" ] && [ -x "$OLDSRV" ]; then return 0; fi
  mkdir -p "$W/old-$ocommit" "$ocache/$ocommit"
  git -C "$ROOT" archive "$ocommit" | tar -x -C "$W/old-$ocommit"
  [ -f "$W/old-$ocommit/Cargo.toml" ] || { echo "could not run: commit $1 could not be read from git"; exit 127; }
  # Built in the scratch folder, each commit in a target folder of its own,
  # one such build at a time (the build lock). The binaries appear in the
  # cache under their names only when whole.
  (cd "$W/old-$ocommit" && HOME="$REAL_HOME" CARGO_TARGET_DIR="$W/old-$ocommit/target" \
    python3 -I "$LIB/run.py" --lock build -- sh -c '
      cargo build -q --release --locked -p oss-verdict-cli -p oss-verdict-server || exit 1
      for b in oss-verdict-server oss-verdict; do
        cp "$CARGO_TARGET_DIR/release/$b" "$1/.$b.new" && mv "$1/.$b.new" "$1/$b" || exit 1
      done' sh "$ocache/$ocommit" >"$W/old-$ocommit.log" 2>&1) \
    || { echo "could not run: commit $1 does not build here: $(tail -c 600 "$W/old-$ocommit.log" | tr '\n' ' ')"; exit 127; }
}
