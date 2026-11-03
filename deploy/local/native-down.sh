#!/usr/bin/env bash
# Tear down the native local stack started by native-up.sh.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
RUN="${OSS_VERDICT_RUN:-$ROOT/.local/run}"
PG_DIR="${OSS_VERDICT_TOOLS:-$ROOT/.local/tools}/pg"

[[ -f "$RUN/pg/postmaster.pid" ]] && "$PG_DIR/bin/pg_ctl" -D "$RUN/pg" stop -m fast 2>/dev/null || true
for svc in otelcol ch; do
  [[ -f "$RUN/$svc.pid" ]] && kill "$(cat "$RUN/$svc.pid")" 2>/dev/null || true
done
echo "stack stopped (data kept under $RUN; delete it to reset)"
