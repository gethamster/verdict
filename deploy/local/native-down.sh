#!/usr/bin/env bash
# Tear down the native local stack started by native-up.sh.
set -uo pipefail
RUN="${M2_RUN:-/workspace/m2/run}"
PG_DIR="${M2_TOOLS:-/workspace/m2/tools}/pg"

[[ -f "$RUN/pg/postmaster.pid" ]] && "$PG_DIR/bin/pg_ctl" -D "$RUN/pg" stop -m fast 2>/dev/null || true
for svc in otelcol ch; do
  [[ -f "$RUN/$svc.pid" ]] && kill "$(cat "$RUN/$svc.pid")" 2>/dev/null || true
done
echo "stack stopped (data kept under $RUN; rm -rf it to reset)"
