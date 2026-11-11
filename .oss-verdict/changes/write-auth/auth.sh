# Helpers of the write-auth scenarios, on top of ../../lib/lib.sh. Sourced by
# each one right after it: `. "$HERE/auth.sh"`. lib.sh gives the scratch
# folder ($W), the server (serve), tokens (tok, sha, cred, ALL) and the
# clean environment; this adds the cast of credentials, raw HTTP requests,
# the CLI with a token, and the request bodies.
EMPTY_SHA=e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
WRITES='"contract:freeze","attempt:write","evidence:write","verdict:issue","outcome:write"'
TRACES='"traces:read"'
# without OP: every operation but OP.
without() { printf '%s' "$ALL" | tr ',' '\n' | grep -vF "\"$1\"" | paste -sd, -; }
# cred_env CALLER TENANT TOKEN OPS ENVS: an entry bound to environments
# (ENVS is the inside of a JSON list, e.g. '"agent"').
cred_env() { printf '{"caller_id":"%s","tenant_id":"%s","token_sha256":"%s","allowed_operations":[%s],"environments":[%s]}' "$1" "$2" "$(sha "$3")" "$4" "$5"; }

# The standard cast: two organizations, an all-operations caller in each, a
# read-only caller, a caller with every write but no read, one caller per
# write operation that lacks just that operation, and a token nobody holds.
T1="t1-$R"; T2="t2-$R"
ADMIN_ID="ci-admin-$R"; READER_ID="reader-$R"
ADMIN=$(tok); READER=$(tok); OTHER=$(tok); NOREAD=$(tok); UNKNOWN=$(tok)
NOFREEZE=$(tok); NOATTEMPT=$(tok); NOEVIDENCE=$(tok); NOVERDICT=$(tok); NOOUTCOME=$(tok)
CREDS="[$(cred "$ADMIN_ID" "$T1" "$ADMIN" "$ALL"),$(cred "$READER_ID" "$T1" "$READER" '"read"'),$(cred "other-admin-$R" "$T2" "$OTHER" "$ALL"),$(cred "no-read-$R" "$T1" "$NOREAD" "$WRITES"),$(cred "no-freeze-$R" "$T1" "$NOFREEZE" "$(without contract:freeze)"),$(cred "no-attempt-$R" "$T1" "$NOATTEMPT" "$(without attempt:write)"),$(cred "no-evidence-$R" "$T1" "$NOEVIDENCE" "$(without evidence:write)"),$(cred "no-verdict-$R" "$T1" "$NOVERDICT" "$(without verdict:issue)"),$(cred "no-outcome-$R" "$T1" "$NOOUTCOME" "$(without outcome:write)")]"
ENVID="auth-env"
# with ENTRIES: the standard cast plus these comma-separated entries.
with() { printf '%s,%s]' "${CREDS%]}" "$1"; }

# refuses NAME [VAR=VALUE...]: the server must exit non-zero without ever
# answering on its port. Sets OUT to what it printed. Returns 1 (and says
# why) when it starts instead.
refuses() {
  rname=$1; shift
  PORT=$(free_port); LOG="$W/$rname.log"; OUT=""
  env DATABASE_URL="sqlite://$W/$rname.db" OSS_VERDICT_ADDR="127.0.0.1:$PORT" "$@" "$SRV" >"$LOG" 2>&1 &
  rpid=$!; SPIDS="$SPIDS $rpid"
  i=0
  while kill -0 "$rpid" 2>/dev/null; do
    if curl -s -o /dev/null --max-time 1 "http://127.0.0.1:$PORT/health"; then
      fail "$rname: the server started and answers on its port"; return 1
    fi
    if [ $i -ge 300 ]; then fail "$rname: the server is still running after 30s"; return 1; fi
    sleep 0.1; i=$((i + 1))
  done
  set +e; wait "$rpid"; rrc=$?; set -e
  OUT=$(cat "$LOG")
  if [ "$rrc" = 0 ]; then fail "$rname: the server exited 0"; return 1; fi
  echo "$rname: exit $rrc: $(printf '%s' "$OUT" | tail -c 400 | tr '\n' ' ')"
}
# says NAME REGEX WHAT: the refusal printed text matching REGEX (extended, case-insensitive).
says() { printf '%s' "$OUT" | grep -qiE "$2" || fail "$1: the message does not name the problem ($3)"; }

# req METHOD PATH AUTH [BODY [KEY]]: one request; AUTH is a token, "-" for
# none, or a whole header line ("Authorization: ..."). Sets ST (the status)
# and B (the file holding the response body); headers go to $B.head.
N=0
req() {
  N=$((N + 1)); B="$W/r$N.json"
  case "$3" in
    -) AUTH="X-No-Auth: 1" ;;
    *": "*) AUTH="$3" ;;
    *) AUTH="Authorization: Bearer $3" ;;
  esac
  if [ $# -ge 4 ]; then
    printf '%s' "$4" > "$W/q$N.json"
    ST=$(curl -s -o "$B" -D "$B.head" -w '%{http_code}' --max-time 30 -X "$1" -H "$AUTH" \
      -H "Idempotency-Key: ${5:-k$N-$R}" -H 'Content-Type: application/json' \
      --data-binary "@$W/q$N.json" "$URL$2") || ST=000
  else
    ST=$(curl -s -o "$B" -D "$B.head" -w '%{http_code}' --max-time 30 -X "$1" -H "$AUTH" "$URL$2") || ST=000
  fi
}
# envelope: the last response is the service's JSON error envelope.
envelope() {
  python3 -I -c 'import json,sys
d=json.load(open(sys.argv[1]))
sys.exit(0 if isinstance(d.get("error"),dict) and isinstance(d["error"].get("code"),str) else 1)' "$B" 2>/dev/null
}
# wantst STATUS WHAT: the last response had STATUS and, for an error, the envelope.
wantst() {
  if [ "$ST" != "$1" ]; then fail "$2: HTTP $ST, want $1 ($(head -c 200 "$B" | tr '\n' ' '))"; return 0; fi
  case "$1" in 4*|5*) envelope || fail "$2: HTTP $1 without a JSON error body ($(head -c 200 "$B"))" ;; esac
}
# jget FILE EXPR: a Python expression over the JSON in FILE (as d); prints
# ERR when FILE is not JSON or the expression fails, and never fails itself.
jget() { python3 -I -c 'import json,sys
try:
    d=json.load(open(sys.argv[1])); v=eval(sys.argv[2])
    print(json.dumps(v) if isinstance(v,(dict,list)) else v)
except Exception as e:
    print("ERR")' "$1" "$2"; }

# tcli AUTH NAME ARGS...: run the CLI with $OSS_VERDICT_TOKEN set to AUTH
# ("-" leaves it unset); stdout to $W/NAME.out, stderr to $W/NAME.err, exit
# code in RC.
tcli() {
  ctok=$1 cname=$2; shift 2
  set +e
  if [ "$ctok" = - ]; then "$OV" "$@" >"$W/$cname.out" 2>"$W/$cname.err"
  else env OSS_VERDICT_TOKEN="$ctok" "$OV" "$@" >"$W/$cname.out" 2>"$W/$cname.err"; fi
  RC=$?
  set -e
}

# mkproj DIR RUN [PROJECT]: a committed git repo whose contract has one check
# `c` running RUN and one mandatory obligation `o` on it.
mkproj() {
  mkdir -p "$1/.oss-verdict"
  cat > "$1/.oss-verdict/contract.toml" <<EOF
project = "${3:-p}"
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
EOF
  echo "$R" > "$1/file.txt"
  git -C "$1" init -q
  git -C "$1" add -A
  git -C "$1" commit -qm init
}

# seed: freeze and run a passing project for $T1 on $URL with the
# all-operations token. Sets SP (its folder), CID (contract id), VID (the
# accepted verdict's id), DIG (its artifact digest) and AID (its attempt).
seed() {
  SP="$W/seed"; mkproj "$SP" "true"
  tcli "$ADMIN" seed-freeze freeze --server "$URL" --tenant "$T1" "$SP"
  [ "$RC" = 0 ] || { echo "FAIL: setup: the CLI cannot freeze with an all-operations token: exit $RC $(cerr seed-freeze)"; exit 1; }
  tcli "$ADMIN" seed-run run --server "$URL" --tenant "$T1" --env "$ENVID" -q --format json "$SP"
  [ "$RC" = 0 ] || { echo "FAIL: setup: the CLI cannot run with an all-operations token: exit $RC $(cerr seed-run)"; exit 1; }
  VID=$(jget "$W/seed-run.out" 'd["id"]'); CID=$(jget "$W/seed-run.out" 'd["contract_id"]')
  DIG=$(jget "$W/seed-run.out" 'd["artifact_digest"]')
  req GET "/v1/evidence?tenant=$T1&contract=$CID" "$READER"
  [ "$ST" = 200 ] || { echo "FAIL: setup: the read token cannot list evidence: HTTP $ST $(head -c 200 "$B")"; exit 1; }
  AID=$(jget "$B" 'd[0]["attempt_id"]')
  case "$VID$CID$AID$DIG" in *ERR*) echo "FAIL: setup: cannot read the seeded records (verdict $VID, contract $CID, attempt $AID)"; exit 1 ;; esac
  echo "seeded: contract $CID, verdict $VID, attempt $AID"
}

# Request bodies that a server without authentication stores (each names
# records that do not exist yet, under $T1).
RAWP="p-raw-$R"; RAWA="att-raw-$R"; EVD="sha256:$(hex 32)"; VDG="sha256:$(hex 32)"
freeze_body() { # TENANT PROJECT
  printf '{"tenant":"%s","project":"%s","thread":"x","version":1,"checks":[],"obligations":[{"id":"o1","claim":"holds","kind":"outcome","mandatory":true,"applicability":"always","scope":"s","evidence_requirement":{"producer":"chk","required_coverage":"all"},"acceptance_rule":"pass","falsifier":"fail","limitations":"l","origin":"explicit_user_requirement"}],"decision_refs":[],"content_hashes":{},"author_model":"acceptance-test"}' "$1" "$2"
}
attempt_body() { # ID ISSUER SUBJECT
  printf '{"id":"%s","thread_id":"main","contract_id":%s,"tenant_id":"%s","project_id":"p","principal_issuer":"%s","principal_subject":"%s","environment_id":"%s"}' "$1" "$CID" "$T1" "$2" "$3" "$ENVID"
}
evidence_body() { # DIGEST ISSUER SUBJECT
  printf '{"contract_id":%s,"obligation_id":"o","attempt_id":"%s","artifact_digest":"%s","environment_id":"%s","procedure_id":"c","producer_identity":"oss-verdict-cli","tenant_id":"%s","principal_issuer":"%s","principal_subject":"%s","observation":{"result":"pass"},"collection_status":"complete","artifact_match":true,"artifact_kind":"git_tree"}' "$CID" "$AID" "$1" "$ENVID" "$T1" "$2" "$3"
}
verdict_body() { # DIGEST ENV ISSUER SUBJECT
  printf '{"tenant":"%s","project":"p","thread":"main","version":1,"artifact_digest":"%s","environment_id":"%s","runner_id":"raw-%s","principal_issuer":"%s","principal_subject":"%s","limitations":[]}' "$T1" "$1" "$2" "$R" "$3" "$4"
}
outcome_body() { # ISSUER SUBJECT
  printf '{"tenant":"%s","verdict_id":%s,"label":"clean","principal_issuer":"%s","principal_subject":"%s"}' "$T1" "$VID" "$1" "$2"
}

# nothing_stored WHY: none of the raw bodies above was stored, read back
# with the read-only token.
nothing_stored() {
  req GET "/v1/contracts/$T1/p/main/1" "$READER"
  [ "$ST" = 200 ] || { fail "$1: the read token cannot read the seeded contract (HTTP $ST)"; return 0; }
  req GET "/v1/contracts/$T1/$RAWP/x/1" "$READER"; [ "$ST" = 404 ] || fail "$1: a refused freeze was stored (GET: HTTP $ST)"
  req GET "/v1/attempts/$T1/$RAWA" "$READER"; [ "$ST" = 404 ] || fail "$1: a refused attempt was stored (GET: HTTP $ST)"
  req GET "/v1/evidence?tenant=$T1&contract=$CID" "$READER"
  if [ "$ST" != 200 ]; then fail "$1: cannot list evidence with the read token (HTTP $ST)"
  elif grep -qF "$EVD" "$B"; then fail "$1: refused evidence was stored"; fi
  req GET "/v1/verdicts/$T1/p/main/1/$VDG/$ENVID" "$READER"; [ "$ST" = 404 ] || fail "$1: a refused verdict was stored (GET: HTTP $ST)"
  req GET "/v1/outcomes?tenant=$T1&verdict=$VID" "$READER"
  if [ "$ST" != 200 ]; then fail "$1: cannot list outcomes with the read token (HTTP $ST)"
  elif [ "$(jget "$B" 'len(d)')" != 0 ]; then fail "$1: a refused outcome was stored"; fi
}

# precondition: this server refuses a request with no token, so a scenario
# that passes is about authentication and not about its absence.
authenticates() {
  req GET "/v1/contracts/$T1/p/main/1" -
  [ "$ST" = 401 ] || fail "precondition: a read with no token got HTTP $ST, not 401; the server does not authenticate"
}

# Bodies with an explicit environment and principal.
attempt_at() { # ID ENV ISSUER SUBJECT
  printf '{"id":"%s","thread_id":"main","contract_id":%s,"tenant_id":"%s","project_id":"p","principal_issuer":"%s","principal_subject":"%s","environment_id":"%s"}' "$1" "$CID" "$T1" "$3" "$4" "$2"
}
evidence_at() { # DIGEST ATTEMPT ENV RESULT ISSUER SUBJECT
  printf '{"contract_id":%s,"obligation_id":"o","attempt_id":"%s","artifact_digest":"%s","environment_id":"%s","procedure_id":"c","producer_identity":"oss-verdict-cli","tenant_id":"%s","principal_issuer":"%s","principal_subject":"%s","observation":{"result":"%s"},"collection_status":"complete","artifact_match":true,"artifact_kind":"git_tree"}' "$CID" "$2" "$1" "$3" "$T1" "$5" "$6" "$4"
}

# oneline NAME: the CLI's stderr for NAME is exactly one line.
oneline() { [ "$(grep -c . "$W/$1.err")" = 1 ] || fail "$1: stderr is not one line: $(cerr "$1")"; }
# refused3 NAME REGEX: exit 3, one line, matching REGEX (extended), and
# "Nothing was recorded."
refused3() {
  [ "$RC" = 3 ] || { fail "$1: exit $RC, want 3 $(cerr "$1")"; return 0; }
  oneline "$1"
  grep -qE -- "$2" "$W/$1.err" || fail "$1: the line does not name $2: $(cerr "$1")"
  grep -qF "Nothing was recorded." "$W/$1.err" || fail "$1: the line does not say \"Nothing was recorded.\": $(cerr "$1")"
}

# A check that logs each run outside the project and passes only once
# $W/gate-open exists, so its result can change while the files do not.
GATE="$W/gate-open"; RANLOG="$W/ran-log"; : > "$RANLOG"
cat > "$W/gated.sh" <<EOF
echo ran >> "$RANLOG"
test -f "$GATE"
EOF
runs() { grep -c . "$RANLOG" || true; }

# fake NAME MODE STATUS: a stand-in service (fake.py) on a free port that
# logs each request to $W/NAME.req and answers STATUS to everything. MODE
# "echo" puts the request's Authorization header in the error message and
# request_id; "record" answers a plain error. Sets FURL and FREQ.
fake() {
  fport=$(free_port); FURL="http://127.0.0.1:$fport"; FREQ="$W/$1.req"; : > "$FREQ"
  python3 -I "$HERE/fake.py" "$fport" "$2" "$3" "$FREQ" >/dev/null 2>&1 &
  SPIDS="$SPIDS $!"
  i=0
  until curl -s -o /dev/null --max-time 1 "$FURL/__ready"; do
    i=$((i + 1)); [ $i -lt 100 ] || { echo "FAIL: setup: the stand-in service did not start"; exit 1; }
    sleep 0.1
  done
}
# leaks WHAT TOKEN FILES...: TOKEN, or 24 characters of it, is in none of FILES.
leaks() {
  lw=$1 lt=$2; shift 2
  for part in "$lt" "$(printf '%s' "$lt" | cut -c5-28)" "$(printf '%s' "$lt" | cut -c29-52)"; do
    hits=$(grep -lF -- "$part" "$@" 2>/dev/null || true)
    [ -z "$hits" ] || { fail "$lw: the token appears in: $(for h in $hits; do basename "$h"; done | sort -u | tr '\n' ' ')"; return 0; }
  done
}
