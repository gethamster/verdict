#!/usr/bin/env bash
# Bring up the local stack from native binaries (no Docker): Postgres (service
# tables), ClickHouse (raw OTel only), OTel Collector contrib (OTLP in,
# clickhouse exporter out). This mirrors docker-compose.yml for boxes without a
# container runtime.
#
# Binaries are NOT vendored. Download them into $M2_TOOLS first (x86_64 linux):
#   clickhouse      - curl https://clickhouse.com/ | sh   (single static binary)
#   otelcol-contrib - github.com/open-telemetry/opentelemetry-collector-releases
#                     release v0.164.1 (this box could only fetch v0.164.0; the
#                     clickhouse exporter schema is identical for our columns).
#   pg (initdb/pg_ctl/postgres) - a relocatable PostgreSQL build, e.g. the
#                     io.zonky.test embedded-postgres binaries (runs without root).
#
# Then:  deploy/local/native-up.sh   and   source the printed env, run tests.
set -euo pipefail

TOOLS="${M2_TOOLS:-/workspace/m2/tools}"
RUN="${M2_RUN:-/workspace/m2/run}"
CH_BIN="$TOOLS/clickhouse"
OTELCOL_BIN="$TOOLS/otelcol-contrib"
PG_DIR="$TOOLS/pg"

for b in "$CH_BIN" "$OTELCOL_BIN" "$PG_DIR/bin/postgres"; do
  [[ -x "$b" ]] || { echo "missing binary: $b (see header for downloads)" >&2; exit 1; }
done

rm -rf "$RUN"; mkdir -p "$RUN"/{ch/data,ch/logs,log}

# ---- ClickHouse -------------------------------------------------------------
cat > "$RUN/ch/config.xml" <<XML
<clickhouse>
    <logger><level>warning</level><console>1</console></logger>
    <http_port>8123</http_port>
    <tcp_port>9000</tcp_port>
    <listen_host>127.0.0.1</listen_host>
    <path>$RUN/ch/data/</path>
    <tmp_path>$RUN/ch/data/tmp/</tmp_path>
    <user_directories><users_xml><path>$RUN/ch/users.xml</path></users_xml></user_directories>
    <mark_cache_size>268435456</mark_cache_size>
</clickhouse>
XML
cat > "$RUN/ch/users.xml" <<'XML'
<clickhouse>
    <profiles><default/></profiles>
    <users><otel>
        <password>otel</password>
        <networks><ip>127.0.0.1</ip></networks>
        <profile>default</profile><quota>default</quota>
        <access_management>1</access_management>
    </otel></users>
    <quotas><default/></quotas>
</clickhouse>
XML
( cd "$RUN/ch" && nohup "$CH_BIN" server --config-file="$RUN/ch/config.xml" > "$RUN/log/ch.log" 2>&1 & echo $! > "$RUN/ch.pid" )
for i in $(seq 1 30); do
  curl -s --max-time 2 "http://localhost:8123/ping" | grep -q Ok && break; sleep 1
done
curl -s "http://otel:otel@localhost:8123/" --data-binary "CREATE DATABASE IF NOT EXISTS otel" >/dev/null
echo "clickhouse up (pid $(cat "$RUN/ch.pid"))"

# ---- OTel Collector ---------------------------------------------------------
cat > "$RUN/otelcol.yaml" <<'YAML'
receivers:
  otlp:
    protocols:
      grpc: { endpoint: 127.0.0.1:4317 }
      http: { endpoint: 127.0.0.1:4318 }
processors:
  batch: { timeout: 1s }
exporters:
  clickhouse:
    endpoint: tcp://127.0.0.1:9000?dial_timeout=10s
    database: otel
    username: otel
    password: otel
    create_schema: true
    traces_table_name: otel_traces
    logs_table_name: otel_logs
    ttl: 0
    timeout: 5s
    retry_on_failure: { enabled: true }
service:
  telemetry: { logs: { level: warn } }
  pipelines:
    traces: { receivers: [otlp], processors: [batch], exporters: [clickhouse] }
    logs:   { receivers: [otlp], processors: [batch], exporters: [clickhouse] }
YAML
nohup "$OTELCOL_BIN" --config="$RUN/otelcol.yaml" > "$RUN/log/otelcol.log" 2>&1 & echo $! > "$RUN/otelcol.pid"
echo "otel-collector up (pid $(cat "$RUN/otelcol.pid"))"

# ---- Postgres ---------------------------------------------------------------
if [[ ! -f "$RUN/pg/PG_VERSION" ]]; then
  LC_ALL=C "$PG_DIR/bin/initdb" -D "$RUN/pg" -U postgres -A trust --encoding=UTF8 > "$RUN/log/initdb.log" 2>&1
fi
"$PG_DIR/bin/pg_ctl" -D "$RUN/pg" -l "$RUN/log/pg.log" \
  -o "-p 5432 -k $RUN -c listen_addresses=127.0.0.1" start
echo "postgres up"

cat <<ENV

# stack up. export these, then run the service-backed tests:
export DATABASE_URL="postgres://postgres@127.0.0.1:5432/postgres"
export OTLP_HTTP_ENDPOINT="http://localhost:4318"
export CLICKHOUSE_URL="http://otel:otel@localhost:8123"
#   cargo test -p oss-verdict-store --test roundtrip_clickhouse
#   cargo test -p oss-verdict-store --test dedup_pg -- --ignored
# tear down with: deploy/local/native-down.sh
ENV
