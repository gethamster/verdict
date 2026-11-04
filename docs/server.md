# Running the service

`oss-verdict-server` serves the same HTTP API the CLI uses, for a team or CI. Point the CLI at it with `--server URL` (or `$OSS_VERDICT_SERVER`).

```sh
git clone https://github.com/gethamster/oss-verdict
cd oss-verdict
DATABASE_URL=sqlite://verdicts.db cargo run -p oss-verdict-server   # serves on :8080
curl localhost:8080/health
```

| Variable | Meaning |
|---|---|
| `DATABASE_URL` | The store: `sqlite://PATH` or `postgres://…` |
| `OSS_VERDICT_ADDR` | The address to listen on. Default `0.0.0.0:8080`; set `127.0.0.1:8080` to keep it local |
| `OSS_VERDICT_MIGRATE=0` | Do not apply migrations on start (they are applied by default) |

For Postgres, ClickHouse and the OpenTelemetry Collector together, run `docker compose -f deploy/local/docker-compose.yml up -d` and use `DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict`.

## The API

| Method | Path | Does |
|---|---|---|
| `GET` | `/health` | Reports the store and its migration version |
| `POST` | `/v1/contracts` | Freeze a contract with its obligations |
| `GET` | `/v1/contracts/{tenant}/{project}/{thread}/{version}` | Read a frozen contract |
| `POST` | `/v1/attempts` | Record an attempt |
| `GET` | `/v1/attempts/{tenant}/{id}` | Read an attempt |
| `POST` | `/v1/evidence` | Attach evidence to an obligation |
| `GET` | `/v1/evidence?tenant=&contract=` | List evidence |
| `POST` | `/v1/verdicts` | Issue a verdict for an artifact |
| `GET` | `/v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}/{environment_id}` | Read a verdict |
| `GET` | `/v1/verdicts?tenant=&decision_ref=` | [List the verdicts that weighed a decision](how-it-works.md#verdicts-by-decision) |

- Every write takes an `Idempotency-Key` header: the first write returns 202, a replay returns 200, and a changed body returns 409.
- Records are insert-only.
- A malformed body is a 400 that says what is wrong ([details](how-it-works.md#requests)).
- A 503 means the store is unavailable; retry.
