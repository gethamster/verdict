# Running the service

`oss-verdict-server` serves the same HTTP API the CLI uses, for a team or CI. Point the CLI at it with `--server URL` (or `$OSS_VERDICT_SERVER`).

```sh
git clone https://github.com/gethamster/oss-verdict
cd oss-verdict
DATABASE_URL="sqlite://$HOME/oss-verdict-server.db" cargo run -p oss-verdict-server   # serves on :8080
curl localhost:8080/health
```

| Variable | Meaning |
|---|---|
| `DATABASE_URL` | The store: `sqlite://PATH` or `postgres://…` |
| `OSS_VERDICT_ADDR` | The address to listen on. Default `0.0.0.0:8080`; set `127.0.0.1:8080` to keep it local |
| `OSS_VERDICT_MIGRATE=0` | Do not apply migrations on start (they are applied by default) |

### Traces

With a Postgres store, the service can follow OpenTelemetry traces from ClickHouse, where an OTel Collector's ClickHouse exporter writes them ([how traces are used](how-it-works.md#traces)).

| Variable | Meaning |
|---|---|
| `OSS_VERDICT_CLICKHOUSE_URL` | ClickHouse's HTTP endpoint, for example `http://otel:otel@localhost:8123`. Setting it turns traces on |
| `OSS_VERDICT_CLICKHOUSE_DATABASE` | The database holding `otel_traces`. Default `otel`; ClickStack keeps it in `default` |
| `OSS_VERDICT_TRACE_POLL_SECS` | How often to read new spans. Default 10 |
| `OSS_VERDICT_TRACE_OVERLAP_SECS` | The overlap: how far before the end of the last span read each read starts, so spans that reach ClickHouse late are still read. Default 600 (10 minutes). Spans are read by when they ended, so this covers export delay only; a span that reaches ClickHouse more than this after it ended is missed |
| `OSS_VERDICT_TRACE_MAX_SPAN_SECS` | How long a span may last and still be sure to be read. Default 86400 (a day). Each read looks back this far for when spans started, from where it starts (the end of the last span read, less the overlap); a span that lasted longer may be missed |

At start the service checks that it can read `otel_traces` with the columns it reads. If ClickHouse refuses the user (HTTP 401 or 403), the service stops with ClickHouse's reason and the setting to check. Anything else, such as a wrong or unreachable host or port, a database or table the Collector has not created yet, or a table without the columns it reads, is logged with what to check and retried, and shows in `/v1/traces/status`.

A failure that retrying may get past (no answer, a timeout, a busy or overloaded ClickHouse, or a Postgres that is unreachable or failing over) is logged as a warning, and as an error once 6 reads in a row have failed; any other failure is logged as an error at once. A read that runs out of time after moving the watermark forward is catching up, not failing; once 6 reads have run out of time since one last read everything there was, it is logged as a warning. A failed read does not end a catch-up.

The local stack in `deploy/local` runs ClickHouse and a Collector on these defaults (`docker compose -f deploy/local/docker-compose.yml up -d clickhouse otel-collector`, then send OTLP to `localhost:4318`).

**The API has no authentication**, and the principal on each write is recorded as given. Keep the service on a private network, or bind it to `127.0.0.1:8080`.

For a local Postgres, run `docker compose -f deploy/local/docker-compose.yml up -d postgres` and use `DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict`.

## The API

| Method | Path | Does |
|---|---|---|
| `GET` | `/health` | Reports the store and its migration version |
| `POST` | `/v1/contracts` | Freeze a contract with its obligations |
| `GET` | `/v1/contracts/{tenant}/{project}/{thread}/{version}` | Read a frozen contract |
| `POST` | `/v1/attempts` | Record an attempt. Its `thread_id` is matched to trace threads when [linking corrections](how-it-works.md#outcomes-and-the-boomerang-rate), unless it is the contract's own thread |
| `GET` | `/v1/attempts/{tenant}/{id}` | Read an attempt |
| `POST` | `/v1/evidence` | Attach evidence to an obligation |
| `GET` | `/v1/evidence?tenant=&contract=` | List evidence, optionally narrowed by `obligation=` and `artifact=` |
| `POST` | `/v1/verdicts` | Issue a verdict for an artifact |
| `GET` | `/v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}/{environment_id}` | Read a verdict |
| `GET` | `/v1/verdicts?tenant=&decision_ref=` | [List the verdicts that weighed a decision](how-it-works.md#verdicts-by-decision) |
| `POST` | `/v1/outcomes` | [Record an outcome](how-it-works.md#outcomes-and-the-boomerang-rate) of an accepted verdict: `tenant`, `verdict_id`, `label` (`boomerang` or `clean`), optional `cites` and `note`, and `principal_issuer` and `principal_subject`. A verdict the organization does not have is a 404, and one that did not accept is a 400 |
| `GET` | `/v1/outcomes?tenant=&verdict=` | A verdict's outcomes, oldest first; 404 for a verdict the organization does not have |
| `GET` | `/v1/metrics/boomerang-rate?tenant=` | The Boomerang Rate; optional `last` (1 to 1000, default 50) and `window_days` (at most 3650, default 7). It returns `observed`, `boomerangs`, `rate` (null when nothing is fully observed), `pending`, `came_back`, `boomerang_verdict_ids` (for each piece that came back, the verdict carrying the boomerang) and `traces_linked` (whether this service links trace corrections itself) |
| `GET` | `/v1/traces/threads/{thread}` | What the traces say about a thread. A thread with none is a 404 while the service reads traces without trouble, and a 503 `traces_unavailable` while its reading has not caught up yet, is failing, has stalled or has stopped (see `/v1/traces/status`) |
| `GET` | `/v1/traces/status` | Whether the service reads traces (`reading`), and in `feed` how that is going: `last_ok_unix` (when a poll last read everything there was), `last_progress_unix` (when a poll last read everything there was or moved the watermark forward; reading the overlap again does not count), `catching_up` and `catching_up_polls` (reads that ran out of time part way through a backlog since one last read everything there was; a failed read neither adds to it nor resets it), `behind_secs` (from the later of `last_ok_unix` and the end of the last span read, to now), `last_error`, `consecutive_failures`, `rejected` (rows, spans and events not stored since this process started; it counts in memory and starts again at 0 on a restart), `stopped`, and `stalled` (no progress for `stall_after_secs`: three poll intervals, or a poll that ran out of time and the interval after it, whichever is longer); and in `feed.linking`, how turning trace corrections into boomerangs is going (`last_ok_unix`, `last_error`, and the boomerangs `recorded` and corrections `unlinked` since this process started). Linking runs separately from reading, so a slow store does not hold reading up. Also how far it has read, and how many spans, events and conflicts it keeps. A service on SQLite answers 404 `traces_not_kept` |

- Every write requires an `Idempotency-Key` header (without one it is a 400): the first write returns 202, a replay returns 200, and a changed body returns 409, as does a replay while the first write is still in progress.
- Records are insert-only.
- A malformed body is a 400 that says what is wrong ([details](how-it-works.md#requests)).
- A 503 means the store is unavailable (`store_unavailable`), or that the service is not reading traces right now (`traces_unavailable`); retry.
