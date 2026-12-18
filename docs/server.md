# Running the service

`oss-verdict-server` serves the same HTTP API the CLI uses, for a team or CI. Point the CLI at it with `--server URL` (or `$OSS_VERDICT_SERVER`), give it a token in `$OSS_VERDICT_TOKEN`, and name the token's organization with `--tenant` (or `$OSS_VERDICT_TENANT`).

For a local trial, start in the repository root. After public release, you can get a copy with the following commands.

```sh
git clone https://github.com/gethamster/verdict
cd verdict
```

Start the server on the loopback interface.

```sh
DATABASE_URL="sqlite://$HOME/oss-verdict-server.db" OSS_VERDICT_AUTH=none \
  cargo run -p oss-verdict-server   # serves on 127.0.0.1:8080 only, without authentication
```

In a second terminal, check the server.

```sh
curl localhost:8080/health
```

For anything but a try on your own machine, give it [credentials](#authentication) instead of `OSS_VERDICT_AUTH=none`.

| Variable | Meaning |
|---|---|
| `OSS_VERDICT_CREDENTIALS` | Who may do what: a JSON array of [credentials](#authentication), on one line. Every route but `/health` then needs a token |
| `OSS_VERDICT_AUTH=none` | Serve without authentication instead. One of the two is required |
| `DATABASE_URL` | The store: `sqlite://PATH` or `postgres://…` |
| `OSS_VERDICT_ADDR` | The address to listen on. Default `0.0.0.0:8080` with credentials, and `127.0.0.1:8080` (this machine only) with `OSS_VERDICT_AUTH=none` |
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
- `OSS_VERDICT_AUTH=none` set: no authentication. Anything that can reach the service can read and write every record, and each write records the principal it gives, except that none may give the issuer `oss-verdict` (a 400), which only a credential records. It listens on `127.0.0.1:8080` unless `OSS_VERDICT_ADDR` says otherwise, and logs a warning at start.
- Neither, both, or `OSS_VERDICT_AUTH` set to anything else (even to nothing): it does not start, and says how to set one.

`OSS_VERDICT_CREDENTIALS` is a JSON array. Each credential gives one token to one caller in one organization:

```json
[
  {"caller_id": "ci-gate", "tenant_id": "acme", "token_sha256": "<64 lowercase hex digits>",
   "allowed_operations": ["read", "attempt:write", "evidence:write", "verdict:issue"],
   "environments": ["ci-gate"]},
  {"caller_id": "merge-gate", "tenant_id": "acme", "token_sha256": "<64 lowercase hex digits>",
   "allowed_operations": ["read"]},
  {"caller_id": "maintainers", "tenant_id": "acme", "token_sha256": "<64 lowercase hex digits>",
   "allowed_operations": ["read", "contract:freeze", "outcome:write"]}
]
```

In an env file (systemd's `EnvironmentFile`, `docker run --env-file`), write it on one line: a value there ends at the end of its line.

- `caller_id`: who uses the token. Every write made with it records `principal_issuer` `oss-verdict` and `principal_subject` this id, which is what `oss-verdict show --issued-by` matches.
- `tenant_id`: the one organization the token may name. It is what the token's clients pass as `--tenant` (or `$OSS_VERDICT_TENANT`).
- `token_sha256`: the SHA-256 of the token, in lowercase hex. The service never holds the token itself.
- `allowed_operations`: one or more of the operations below.
- `environments` (optional): the environment ids the token's attempts, evidence and verdicts may be for. Any other, or none, is a 403. Without it, the token may write for every environment, including a gate's: give every writing credential its own environments when a gate reads the service ([CI and merge gates](ci-and-gates.md#how-a-gates-verdicts-are-made)).

| Operation | Allows |
|---|---|
| `read` | Every `GET` route but `/health`, `/v1/whoami` and the trace routes |
| `traces:read` | Every `GET /v1/traces/...` route. Traces carry no organization, so this reads every organization's traces, whatever the credential's `tenant_id` |
| `contract:freeze` | `POST /v1/contracts` |
| `attempt:write` | `POST /v1/attempts`; with the next two, `POST /v1/runs` |
| `evidence:write` | `POST /v1/evidence`; with the other two, `POST /v1/runs` |
| `verdict:issue` | `POST /v1/verdicts`; with the other two, `POST /v1/runs` |
| `verdict:redo` | On top of those three, a `POST /v1/runs` that [redoes a verdict](#redoing-a-verdict) (its body has `redo`) |
| `outcome:write` | `POST /v1/outcomes` |

`oss-verdict run` records in one request, `POST /v1/runs`, which writes an attempt, evidence and a verdict and so needs `attempt:write`, `evidence:write` and `verdict:issue` together: lacking any one is a 403 that names it. A credential that could run before can still run, with nothing new to grant. Redoing a verdict is the exception: it is a new operation, `verdict:redo`, that no existing credential has until you add it. Give it to the people or the service operating a gate, never to the callers whose work is judged ([why](ci-and-gates.md#redoing-a-gates-verdict)).

`oss-verdict run` needs `read`, `attempt:write`, `evidence:write` and `verdict:issue`, and `run --redo` needs `verdict:redo` as well; `freeze` needs `read` and `contract:freeze`; `show` and `rate` need `read`; `traces` needs `traces:read`; `outcome` needs `outcome:write`. `run` and `freeze` first ask `GET /v1/whoami`, and stop with exit 3, before running any check and with nothing recorded, when the credential lacks one of those operations, is for another organization, or is bound to other environments.

Withholding `contract:freeze` from a job does not make its verdicts trustworthy: a token with `evidence:write` and `verdict:issue` can post passing evidence for failing files through the API and issue an accept. A gate trusts one caller, bound to the gate's environment, and reads only that caller's verdicts ([CI and merge gates](ci-and-gates.md#how-a-gates-verdicts-are-made)).

To make a token and its hash:

```sh
token=$(printf 'ovt_%s\n' "$(openssl rand -base64 33 | tr '+/' '-_')")   # keep it in a secret store
printf %s "$token" | sha256sum | cut -d' ' -f1                           # its token_sha256 (shasum -a 256 on macOS)
```

A token starts with `ovt_` and is 32 to 4096 bytes, with no whitespace around it. The service refuses any other (401), and the CLI refuses one before sending it.

The service does not start, and names the credential and the problem (never a token), when the value is not a JSON array or is an empty one; a credential is not an object, lacks a field, or has one other than `environments`; `caller_id` or `tenant_id` is empty, over 255 bytes, or holds a space or a control character; `token_sha256` is not 64 lowercase hex digits (as a token pasted there is not), or is the SHA-256 of the empty string; two credentials have the same `token_sha256`; `allowed_operations` is empty or names an unknown operation; or `environments` is not a non-empty array of environment ids.

To rotate a token, add a credential with the new token's hash and the same `caller_id`, restart the service, move the callers to the new token, then remove the old credential and restart again. The service reads its credentials only when it starts. An `Idempotency-Key` belongs to one credential, so a request retried across the switch is a new request.

With credentials:

- A request sends `Authorization: Bearer <token>`, once. The service compares the token's SHA-256 in constant time with every credential's.
- No token, a malformed one, or one no credential holds: 401 `unauthorized`, with `WWW-Authenticate: Bearer` and a message saying which.
- A token whose credential does not allow the route's operation, a request that names another organization, or a write for an environment the credential is not bound to: 403 `forbidden`, naming what is missing. The organization is read wherever a request names it: in the path (`{tenant}`), the query (`tenant=`) and the body (`tenant`, `tenant_id`). Each must be the credential's, and the refusal names both. A route that is for one organization and names none is a 400.
- `GET /v1/whoami` answers any known token, with no operation needed: its `caller_id`, `tenant_id`, `allowed_operations` and `environments` (`null` for every environment). A service without credentials answers 404.
- Nothing is stored or read for a refused request, and its `Idempotency-Key` stays free.
- `/health` is open to all.
- Every write records the credential's principal (`oss-verdict` and the `caller_id`), whatever principal the body gives, or if it gives none. A contract records no principal yet; the service logs each freeze, with its caller, at info.
- An `Idempotency-Key` belongs to one credential: another credential's key, even one of the same caller, neither replays nor blocks yours.
- One write needs no credential: a service that [reads traces](how-it-works.md#outcomes-and-the-boomerang-rate) records boomerang outcomes from trace corrections itself, as `oss-verdict-server`/`trace`. It is part of the service, not a request.
- Records written before credentials were turned on, by a service with `OSS_VERDICT_AUTH=none`, or straight into its database (`--store postgres://…`), carry the principal their writer gave, unverified.
- Tokens never appear in the service's logs, errors or replies. Refusals are logged as warnings, with the request id and, for a 403, the caller and any organization the request named.
- The service speaks plain HTTP. Put it behind TLS whenever a token crosses a network you do not trust.

## The API

| Method | Path | Does |
|---|---|---|
| `GET` | `/health` | Reports the store, its migration version and, in `features`, what this service can do that an earlier one could not: `runs` means it has `POST /v1/runs` |
| `GET` | `/v1/whoami` | The credential the token belongs to ([authentication](#authentication)) |
| `POST` | `/v1/contracts` | Freeze a contract with its obligations |
| `GET` | `/v1/contracts/{tenant}/{project}/{thread}/{version}` | Read a frozen contract |
| `POST` | `/v1/attempts` | Record an attempt. Its `thread_id` is matched to trace threads when [linking corrections](how-it-works.md#outcomes-and-the-boomerang-rate), unless it is the contract's own thread. Optional `kind`, `cost_usd` and `duration_secs` say what the work was and took; a cost or duration that is not a number of 0 or more is a 400 |
| `GET` | `/v1/attempts/{tenant}/{id}` | Read an attempt |
| `POST` | `/v1/evidence` | Attach evidence to an obligation |
| `GET` | `/v1/evidence?tenant=&contract=` | List evidence, optionally narrowed by `obligation=` and `artifact=` |
| `GET` | `/v1/evidence/latest?tenant=&contract=` | The latest piece of evidence each check (`procedure_id`) produced for the contract, for any files in any environment: at most one per check, however many runs recorded evidence. With `&environment=`, the latest each check produced in that environment, which is what `run` reads to [reuse a check's pass](cli.md#inputs-and-reuse) |
| `POST` | `/v1/verdicts` | Issue a verdict for an artifact. It weighs every piece of evidence stored for the artifact. It only ever issues revision 1: when the artifact already has a verdict in that environment, redone or not, it is a 409 |
| `POST` | `/v1/runs` | [Record a run](#recording-a-run): its attempt, its evidence and its verdict, in one transaction. With `redo`, the verdict [replaces the one there](#redoing-a-verdict) |
| `GET` | `/v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}/{environment_id}` | Read the verdict for an artifact in an environment: its newest revision, with `revision`, `revises` and `redo_reason` |
| `GET` | `/v1/verdicts?tenant=&decision_ref=` | [List the verdicts that weighed a decision](how-it-works.md#verdicts-by-decision) |
| `POST` | `/v1/outcomes` | [Record an outcome](how-it-works.md#outcomes-and-the-boomerang-rate) of an accepted verdict: `tenant`, `verdict_id`, `label` (`boomerang` or `clean`), optional `cites` and `note`, and `principal_issuer` and `principal_subject` (with credentials, the credential's are recorded instead, and they may be left out). A verdict the organization does not have is a 404, and one that did not accept is a 400 |
| `GET` | `/v1/outcomes?tenant=&verdict=` | A verdict's outcomes, oldest first; 404 for a verdict the organization does not have |
| `GET` | `/v1/metrics/boomerang-rate?tenant=` | The Boomerang Rate; optional `last` (1 to 1000, default 50) and `window_days` (at most 3650, default 7). It returns `observed`, `boomerangs`, `rate` (null when no work meets the minimum age), `so_far` ([current results](#rate-since-acceptance)), `pending`, `came_back`, `boomerang_verdict_ids` (for each piece that came back, the verdict carrying the boomerang) and `traces_linked` (whether this service links trace corrections itself) |
| `GET` | `/v1/metrics/attempts?tenant=&by=` | The attempts started in the last `since_days` (1 to 3650, default 30), one group per value of `by` (`model`, `harness` or `kind`), with those that have none as `(none)`. It returns `by`, `since_days` and `groups`, each with `key`, `attempts`, `accepted`, `rejected`, `boomerangs` (accepted ones with a boomerang outcome), `cost_usd` and `duration_secs` (totals) ([counting attempts by label](cli.md#counting-attempts-by-label)) |
| `GET` | `/v1/traces/threads/{thread}` | What the traces say about a thread. A thread with none is a 404 while the service reads traces without trouble, and a 503 `traces_unavailable` while its reading has not caught up yet, is failing, has stalled or has stopped (see `/v1/traces/status`) |
| `GET` | `/v1/traces/status` | Whether the service reads traces (`reading`), and in `feed` how that is going: `last_ok_unix` (when a poll last read everything there was), `last_progress_unix` (when a poll last read everything there was or moved the watermark forward; reading the overlap again does not count), `catching_up` and `catching_up_polls` (reads that ran out of time part way through a backlog since one last read everything there was; a failed read neither adds to it nor resets it), `behind_secs` (from the later of `last_ok_unix` and the end of the last span read, to now), `last_error`, `consecutive_failures`, `rejected` (rows, spans and events not stored since this process started; it counts in memory and starts again at 0 on a restart), `stopped`, and `stalled` (no progress for `stall_after_secs`: three poll intervals, or a poll that ran out of time and the interval after it, whichever is longer); and in `feed.linking`, how turning trace corrections into boomerangs is going (`last_ok_unix`, `last_error`, and the boomerangs `recorded` and corrections `unlinked` since this process started). Linking runs separately from reading, so a slow store does not hold reading up. Also how far it has read, and how many spans, events and conflicts it keeps. A service on SQLite answers 404 `traces_not_kept` |

- Every write requires an `Idempotency-Key` header (without one it is a 400): the first write returns 202, a replay returns 200, and a changed body returns 409, as does a replay while the first write is still in progress. A replay stores nothing and its reply says only that it replayed (`{"replayed": true}`), so a client whose first reply was lost sends the same request again with the same key and then reads the record back. With credentials, keys are per caller.
- Records are insert-only.
- A malformed body is a 400 that says what is wrong ([details](how-it-works.md#requests)).
- A 503 means the store is unavailable (`store_unavailable`), or that the service is not reading traces right now (`traces_unavailable`); retry.

### Recording a run

`POST /v1/runs` records a whole run in one request, and the service stores it in one transaction: the attempt, the evidence and the verdict are all stored, or none of them is. It is how `oss-verdict run` records.

- What the three records share is given once, at the top of the body, so they cannot disagree: `tenant`, `project`, `thread` and `version` (the frozen contract), `artifact_digest`, `environment_id`, and `principal_issuer` and `principal_subject` (with credentials, the credential's are recorded instead).
- `attempt` holds the attempt's own fields: `id`, and optionally `thread_id` (the contract's thread when left out) and the model, tool and work fields (`kind`, `cost_usd`, `duration_secs`) `POST /v1/attempts` takes. The verdict the run issues is linked to this attempt, so `GET /v1/metrics/attempts` counts the attempt by it.
- `evidence` is a list, stored in the order given. Each piece holds `obligation_id`, `collection_status`, `artifact_match` and `observation`, and optionally `procedure_id`, `procedure_version`, `producer_identity`, `check_run_id` and `limitations`.
- `runner_id` and optional `limitations` are the verdict's. `artifact_kind` and `artifact_ref` describe the artifact, which is registered on first reference as `POST /v1/evidence` does.
- A field in `attempt` or in a piece of evidence other than those is a 400, so neither can name another contract, artifact, environment or principal.
- The verdict weighs only the evidence in the request, by [the same rules](how-it-works.md#verdicts) as `POST /v1/verdicts`. Evidence stored earlier for the same artifact, such as what a run that stopped part way left through the separate routes, is not weighed, and stays stored.
- The reply holds the stored `attempt`, `evidence` and `verdict`. Each of the verdict's obligations cites the ids its evidence was just stored under.
- If a verdict already exists for that contract, artifact and environment, nothing is stored and the reply is the 409 `conflict` that `POST /v1/verdicts` gives. Any other refusal (a taken attempt id, malformed evidence, an obligation the contract does not have) stores nothing either.

`POST /v1/attempts`, `POST /v1/evidence` and `POST /v1/verdicts` stay for API callers that record piece by piece.

### Correction links and follow-up

For `POST /v1/outcomes`, the optional integer `corrected_by` identifies the verdict for a repair. Use it with `label: "boomerang"` and no `cites` value. For a new declaration, both verdicts must be the latest accepted revisions of different files in the same project and organization. The repair must have a later verdict ID. The stored citation is `verdict:<id>`. The service validates and records the declaration atomically. A concurrent recheck cannot supersede a verdict between validation and insertion. An exact replay can confirm an existing declaration under another idempotency key, including after a recheck. It never adds another outcome. The caller declares the relationship. The service does not verify that the change fixed the defect.

The response to `GET /v1/metrics/boomerang-rate` includes `follow_up`. It contains the counts `held`, `corrected` and `unknown`, and the fractions `coverage`, `lower` and `upper`. See [follow-up at a specific age](how-it-works.md#follow-up-at-a-specific-age). The separate `history` object counts all correction reports for this tenant, including outcomes on superseded revisions. It reports `reports`, `corrected_acceptances` (distinct original verdict IDs), `manual` and `trace`. Neither `last` nor `window_days` limits history. Older services can omit either object.

### Rate since acceptance

`GET /v1/metrics/boomerang-rate` also returns `so_far` for the latest `last` accepted file sets regardless of `window_days`. Older services can omit this object. The top-level fields keep their existing minimum age of seven days unless you specify `window_days`.

- `accepted` equals `corrected` + `checked_clean` + `unknown`. Each file set counts once per contract version. A correction takes precedence over a clean report. `boomerang_verdict_ids` lists one verdict for each file set with a correction.
- `rate` is `corrected / accepted`. `corrected_per_10000` is that fraction times 10,000. Two corrected file sets out of 500 give 40 per 10,000 accepted file sets. A file set with several reports still counts once.
- `coverage` is `(corrected + checked_clean) / accepted`. All three ratios are null when `accepted` is zero.
- `age_seconds` gives time since acceptance. `clean_after_seconds` gives time from acceptance to the last clean report among file sets without a correction. `corrected_after_seconds` gives time from acceptance to the first correction report. Each value has `min` and `max` in whole seconds, or is null when its group is empty.

### Redoing a verdict

A run can replace the verdict its files already have in an environment. It is how `oss-verdict run --redo` records.

- The body of `POST /v1/runs` also holds `"redo": {"revises": ID, "reason": "..."}`: the id of the verdict to replace and why. An empty or blank `reason`, or a `revises` below 1, is a 400.
- `revises` must be the newest verdict for that contract, artifact and environment. The run's verdict is then stored as the next revision (`revision` one higher), with `revises` and `redo_reason` set, together with its attempt and evidence.
- Every verdict carries `revision` (1 for the first), `revises` (the id of the verdict it replaced, `null` for revision 1) and `redo_reason` (`null` for revision 1). Earlier revisions stay stored, and the newest revision is the verdict that counts: it is the one `GET /v1/verdicts/{tenant}/.../{environment_id}` returns, whatever it decided.
- A stale redo is a 409 `conflict` that stores nothing: `revises` names a verdict that is not the newest any more (another run redid it first), a verdict for other files or another environment, or the files have no verdict at all. Read the newest verdict and decide again. Of two redos of one verdict sent at once, one is stored and the other gets that 409.
- With credentials, the request needs `verdict:redo` on top of `attempt:write`, `evidence:write` and `verdict:issue`. Without it the reply is a 403 that names `verdict:redo`, and nothing is stored. A credential bound to `environments` redoes only for them.
- A run without `redo` never replaces a verdict: for files already judged in that environment it is the 409 above, however many revisions there are.
- A boomerang counts against work only while the verdict it was recorded on is the newest revision. The [Boomerang Rate](how-it-works.md#outcomes-and-the-boomerang-rate) and the trace link read the newest revision of each verdict, so a verdict that was redone, and the outcomes recorded on it, are kept but no longer counted.

### Upgrading

Upgrade the service before the CLIs that use it. An older `oss-verdict` keeps working with a newer service, because the routes it uses stay; it reads the newest revision of a verdict that was redone, and cannot redo one itself. A store written by an earlier version upgrades in place when the service (or the CLI, for a local file) first opens it: its verdicts become revision 1. A newer `oss-verdict run` needs a service that has `POST /v1/runs`: it reads `features` from `GET /health` first, and against an older service it stops with exit 3 before any check runs, records nothing and says to upgrade the service.

### Change verdict evidence

A delivery controller may supply `change` on `POST /v1/runs`, an object naming
`project`, `thread`, `repository` and the exact `head`. The usual run permissions
apply: the controller needs `attempt:write`, `evidence:write` and `verdict:issue`.
When `change` is present, `attempt.generation_settings` must be an object or null;
the service stores the identity in its reserved `_oss_verdict_change` key without
removing the caller's settings. The attempt, verdict and evidence are stored in
one transaction. A separate controller can hold the writer credential instead of
the agent sandbox. The controller must supply the exact revision it judged.

`GET /v1/change-verdicts/{tenant}/{project}/{thread}/{repository}/{head}` needs
`read` for that tenant. It returns an array, empty until a matching run exists.
Each entry contains the stored verdict, its frozen contract (including its
digest) and only evidence cited by that verdict's obligation rows. Earlier
verdict revisions remain stored; when multiple revisions of the same verdict
are recorded for the change, the highest revision is returned. The same records
are available by exact verdict identity at
`GET /v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}/{environment_id}/report`.
These records report observations; consumers decide how to use them.
