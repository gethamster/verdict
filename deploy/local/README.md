# Local stack

Postgres (the service's own tables), ClickHouse (raw OTel only) and the OTel Collector (OTLP in, ClickHouse exporter out). Two ways to run it; both expose the same endpoints, so the service-backed tests (`roundtrip_clickhouse`, and the Postgres tests run with `--ignored`) work against either.

**Docker:**

```sh
docker compose -f deploy/local/docker-compose.yml up -d
export DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict
export OTLP_HTTP_ENDPOINT=http://localhost:4318 CLICKHOUSE_URL=http://otel:otel@localhost:8123
OSS_VERDICT_AUTH=none cargo run -p oss-verdict-server   # no authentication; applies migrations, then serves on 127.0.0.1:8080 only
curl -s -X POST $OTLP_HTTP_ENDPOINT/v1/traces -H 'content-type: application/json' \
  --data @fixtures/thread_happy.json
```

**Native binaries (no Docker):** `deploy/local/native-up.sh` starts the same three services from binaries in `.local/tools` and prints the environment to export; `native-down.sh` stops them. The script header lists the downloads.

Notes:

- Postgres keeps everything in schema `oss_verdict`.
- The collector's ClickHouse exporter creates `otel_traces` and `otel_logs` itself (`create_schema: true`). Tested with otelcol-contrib v0.164.0 and ClickHouse 26.11.
- Attributes are stored in `Map(String, String)`, so array attributes such as `verdict.shims` arrive as JSON strings, and span events land in the `Events.*` nested columns of `otel_traces`.
- Credentials here are throwaway local values.
