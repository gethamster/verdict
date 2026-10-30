# Local stack

Two ways to run it. Both expose the same endpoints, so the service-backed tests
(`roundtrip_clickhouse`, `dedup_pg`) run against either.

**Docker (if available):**

```sh
docker compose -f deploy/local/docker-compose.yml up -d
export DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict
export OTLP_HTTP_ENDPOINT=http://localhost:4318 CLICKHOUSE_URL=http://otel:otel@localhost:8123
cargo run -p oss-verdict-server        # applies migrations, then serves on :8080
curl -s -X POST $OTLP_HTTP_ENDPOINT/v1/traces -H 'content-type: application/json' \
  --data @fixtures/thread_happy.json
```

**Native binaries (no Docker):** `deploy/local/native-up.sh` starts Postgres,
ClickHouse and otelcol-contrib from `$M2_TOOLS` and prints the env to export;
`native-down.sh` stops them. See the script header for the binary downloads.
This is how the M2 round-trip was exercised for real on a Docker-less box.

- **Postgres 17** holds the service's own tables in schema `oss_verdict`, in its own database. It is never System's database.
- **ClickHouse** holds only raw OTel data, in `otel_traces` and `otel_logs`. The collector's clickhouse exporter creates these tables (`create_schema: true`, collector-contrib v0.164.1).
- Credentials here are throwaway local values.
- **Verified by running the native stack (M2):** the exporter config keys are
  correct; the clickhouse exporter creates `otel_traces`/`otel_logs` with
  `create_schema: true`; `SpanAttributes` is `Map(String, String)`; array
  attributes (`supabuild.shims`) are stored as a JSON string `["shim_a","shim_b"]`;
  span events land in the `Events.Name` / `Events.Attributes` nested arrays (no
  `EventName` column on traces). Exercised with otelcol-contrib **v0.164.0**
  (v0.164.1 was not yet published to the release mirror; exporter columns match)
  and ClickHouse 26.11.
- **OPEN:**
  - ClickStack image and version (not added because unverified).
  - ClickHouse server version pin (compose still says 25.8; tested on 26.11).
  - Raw TTL and retention.
