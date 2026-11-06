# Running the service

`oss-verdict-server` serves the same HTTP API the CLI uses, for a team or CI. Point the CLI at it with `--server URL` (or `$OSS_VERDICT_SERVER`), and give the CLI its token in `$OSS_VERDICT_TOKEN`.

```sh
git clone https://github.com/gethamster/oss-verdict
cd oss-verdict
DATABASE_URL="sqlite://$HOME/oss-verdict-server.db" OSS_VERDICT_AUTH=none \
  cargo run -p oss-verdict-server   # serves on :8080, without authentication
curl localhost:8080/health
```

For anything but a try on your own machine, give it [credentials](#authentication) instead of `OSS_VERDICT_AUTH=none`.

| Variable | Meaning |
|---|---|
| `OSS_VERDICT_CREDENTIALS` | Who may do what: a JSON array of [credentials](#authentication). Every route but `/health` then needs a token |
| `OSS_VERDICT_AUTH=none` | Serve without authentication instead. One of the two is required |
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

For a local Postgres, run `docker compose -f deploy/local/docker-compose.yml up -d postgres` and use `DATABASE_URL=postgres://postgres:postgres@localhost:5432/oss_verdict`.

## Authentication

The service starts only when told how to authenticate:

- `OSS_VERDICT_CREDENTIALS` set: every route but `/health` needs a token that one of the credentials holds.
- `OSS_VERDICT_AUTH=none` set: no authentication. Anything that can reach the service can read and write every record, and each write records the principal it gives. The service logs a warning at start. Keep such a service on your own machine (`OSS_VERDICT_ADDR=127.0.0.1:8080`).
- Neither, both, or `OSS_VERDICT_AUTH` set to anything else (even to nothing): it does not start, and says how to set one.

`OSS_VERDICT_CREDENTIALS` is a JSON array. Each credential gives one token to one caller in one organization:

```json
[
  {"caller_id": "ci", "tenant_id": "acme", "token_sha256": "<64 lowercase hex digits>",
   "allowed_operations": ["read", "attempt:write", "evidence:write", "verdict:issue"]},
  {"caller_id": "maintainers", "tenant_id": "acme", "token_sha256": "<64 lowercase hex digits>",
   "allowed_operations": ["read", "contract:freeze", "outcome:write"]}
]
```

- `caller_id`: who uses the token. Every write made with it records `principal_issuer` `oss-verdict` and `principal_subject` this id.
- `tenant_id`: the one organization the token may name.
- `token_sha256`: the SHA-256 of the token, in lowercase hex. The service never holds the token itself.
- `allowed_operations`: one or more of the operations below. A credential may list several, unlike credentials that allow one operation each, because one CI job needs several.

| Operation | Allows |
|---|---|
| `read` | Every `GET` route but `/health` |
| `contract:freeze` | `POST /v1/contracts` |
| `attempt:write` | `POST /v1/attempts` |
| `evidence:write` | `POST /v1/evidence` |
| `verdict:issue` | `POST /v1/verdicts` |
| `outcome:write` | `POST /v1/outcomes` |

`oss-verdict run` needs `read`, `attempt:write`, `evidence:write` and `verdict:issue`; `show` and `rate` need `read`; `freeze` needs `contract:freeze`; `outcome` needs `outcome:write`. Keep `contract:freeze` for the people or job that freeze contracts, never the job that judges a change ([CI and merge gates](ci-and-gates.md#where-the-token-lives)).

To make a token and its hash:

```sh
token=$(openssl rand -hex 32)                        # keep it in a secret store
printf %s "$token" | sha256sum | cut -d' ' -f1      # its token_sha256 (shasum -a 256 on macOS)
```

The service does not start, and names the credential and the problem (never a token), when the value is not a JSON array or is an empty one; a credential is not an object, or lacks a field or has another; `caller_id` or `tenant_id` is empty, over 255 bytes, or holds a space or a control character; `token_sha256` is not 64 lowercase hex digits, or is the SHA-256 of the empty string; two credentials have the same `token_sha256`; or `allowed_operations` is empty or names an unknown operation.

With credentials:

- A request sends `Authorization: Bearer <token>`, once. A token is 32 to 4096 bytes, with no whitespace around it. The service compares its SHA-256 in constant time with every credential's.
- No token, or one no credential holds: 401 `unauthorized`, with `WWW-Authenticate: Bearer`.
- A token whose credential does not allow the route's operation, or a request that names another organization: 403 `forbidden`. The organization is read wherever a request names it: in the path (`{tenant}`), the query (`tenant=`) and the body (`tenant`, `tenant_id`). Each must be the credential's. A route that is for one organization and names none is a 400.
- Nothing is stored or read for a refused request, and its `Idempotency-Key` stays free.
- `/health` is open to all.
- The trace routes need only `read`. Traces carry no organization, so any token with `read` sees every thread's summary and how reading is going.
- Every write records the credential's principal (`oss-verdict` and the `caller_id`), whatever principal the body gives, or if it gives none. A contract records no principal.
- An `Idempotency-Key` belongs to one credential: another caller's key neither replays nor blocks yours.
- Tokens never appear in the service's logs, errors or replies. Refusals are logged as warnings, with the request id and, for a 403, the caller.
- The service speaks plain HTTP. Put it behind TLS whenever a token crosses a network you do not trust.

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
| `POST` | `/v1/outcomes` | [Record an outcome](how-it-works.md#outcomes-and-the-boomerang-rate) of an accepted verdict: `tenant`, `verdict_id`, `label` (`boomerang` or `clean`), optional `cites` and `note`, and `principal_issuer` and `principal_subject` (with credentials, the credential's are recorded instead, and they may be left out). A verdict the organization does not have is a 404, and one that did not accept is a 400 |
| `GET` | `/v1/outcomes?tenant=&verdict=` | A verdict's outcomes, oldest first; 404 for a verdict the organization does not have |
| `GET` | `/v1/metrics/boomerang-rate?tenant=` | The Boomerang Rate; optional `last` (1 to 1000, default 50) and `window_days` (at most 3650, default 7). It returns `observed`, `boomerangs`, `rate` (null when nothing is fully observed), `pending`, `came_back`, `boomerang_verdict_ids` (for each piece that came back, the verdict carrying the boomerang) and `traces_linked` (whether this service links trace corrections itself) |
| `GET` | `/v1/traces/threads/{thread}` | What the traces say about a thread. A thread with none is a 404 while the service reads traces without trouble, and a 503 `traces_unavailable` while its reading has not caught up yet, is failing, has stalled or has stopped (see `/v1/traces/status`) |
| `GET` | `/v1/traces/status` | Whether the service reads traces (`reading`), and in `feed` how that is going: `last_ok_unix` (when a poll last read everything there was), `last_progress_unix` (when a poll last read everything there was or moved the watermark forward; reading the overlap again does not count), `catching_up` and `catching_up_polls` (reads that ran out of time part way through a backlog since one last read everything there was; a failed read neither adds to it nor resets it), `behind_secs` (from the later of `last_ok_unix` and the end of the last span read, to now), `last_error`, `consecutive_failures`, `rejected` (rows, spans and events not stored since this process started; it counts in memory and starts again at 0 on a restart), `stopped`, and `stalled` (no progress for `stall_after_secs`: three poll intervals, or a poll that ran out of time and the interval after it, whichever is longer); and in `feed.linking`, how turning trace corrections into boomerangs is going (`last_ok_unix`, `last_error`, and the boomerangs `recorded` and corrections `unlinked` since this process started). Linking runs separately from reading, so a slow store does not hold reading up. Also how far it has read, and how many spans, events and conflicts it keeps. A service on SQLite answers 404 `traces_not_kept` |

- Every write requires an `Idempotency-Key` header (without one it is a 400): the first write returns 202, a replay returns 200, and a changed body returns 409, as does a replay while the first write is still in progress. With credentials, keys are per caller.
- Records are insert-only.
- A malformed body is a 400 that says what is wrong ([details](how-it-works.md#requests)).
- A 503 means the store is unavailable (`store_unavailable`), or that the service is not reading traces right now (`traces_unavailable`); retry.
