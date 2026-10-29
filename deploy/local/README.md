# Local stack

```sh
docker compose -f deploy/local/docker-compose.yml up -d
export DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict
export OTLP_HTTP_ENDPOINT=http://localhost:4318 CLICKHOUSE_URL=http://otel:otel@localhost:8123
cargo run -p oss-verdict-server        # applies migrations, then serves on :8080
curl -s -X POST $OTLP_HTTP_ENDPOINT/v1/traces -H 'content-type: application/json' \
  --data @fixtures/thread_happy.json
```

- **Postgres 17** holds the service's own tables in schema `oss_verdict`, in its own database. It is never System's database.
- **ClickHouse** holds only raw OTel data, in `otel_traces` and `otel_logs`. The collector's clickhouse exporter creates these tables (`create_schema: true`, collector-contrib v0.164.1).
- Credentials here are throwaway local values.
- **OPEN:**
  - ClickStack image and version (not added because unverified).
  - ClickHouse server version pin.
  - Raw TTL and retention.
  - The exporter config keys have not been checked by running the stack. Docker was not available when this was written.
