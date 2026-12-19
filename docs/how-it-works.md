# How it works

```
freeze ──▶ contract (obligations + checks, digest fixed)
             │
the work ──▶ files ──▶ artifact digest
             │
run ───────▶ attempt ──▶ evidence (one per obligation) ──▶ verdict
                                                    accept · reject · gather_evidence
```

1. A **contract** is frozen before the work. It lists **obligations**: claims the finished work must make true, each with a falsifier and a check.
2. After the work, an **attempt** records one try. It can name the model and the harness that did the work ([model and harness](cli.md#model-and-harness)). The files are identified by an **artifact** digest.
3. Each check's result is attached as **evidence** about one obligation and that artifact.
4. The **verdict** gives every obligation a state and makes one decision from the mandatory ones.

Every record is insert-only, in whichever [store](cli.md#where-records-are-kept) you choose: SQLite by default, Postgres, or memory. The rules below are the same on every store.

## Contracts and obligations

A contract is frozen before work starts. It names the tenant, project, thread and version, and lists its obligations. Each obligation has:

- a `claim`, a `kind` and a `mandatory` flag;
- an `origin`: where the obligation came from;
- an `evidence_requirement`: the `producer` whose evidence counts, the coverage it needs, and an optional `min_confidence`;
- an `acceptance_rule` and a `falsifier`;
- optionally, a `decision_ref`: the decision this obligation enforces. It is an opaque label: verdict stores and matches it and never reads into it, so it may be whatever names the decision where the project keeps its decisions, such as a decision record's id (a UUID, say), an ADR path or a URL.

In `contract.toml`, an obligation's `check` sets its producer: only that check's results count as its evidence.

The contract is stored with a `sha256:` digest over its canonical JSON (RFC 8785). Obligation ids must be unique. A `decision_ref`, when present, is matched exactly, so it must not be empty, start or end with whitespace, or contain control characters, and is at most 512 characters.

**Kinds and origins can be your own.** The known kinds are `outcome`, `preservation`, `integration`, `lifecycle`, `efficiency`, `provenance`, `authorization` and `reversibility`; the known origins are `explicit_user_requirement`, `policy_default` and `provisional_interpretation`. A project can use any other name: lowercase ASCII letters, digits and `_ - . : /`, starting with a letter, at most 64 characters (`security`, `data-loss`, `acme:perf`, `review_finding`). A name that matches a known one is the known one. Kinds and origins organize coverage and make misses easy to find in the stored contracts; they never change a state or a decision. A malformed name is refused, naming the field and the rule.

## Evidence

Evidence links one observation to one obligation, one attempt and one artifact digest. An observation is the raw result of a check: `pass`, `fail`, `error` (could not run) or `skip`, optionally with a `confidence` from 0 to 1. Evidence is refused when its result, confidence or collection status is malformed, when its obligation is not in the contract, or when its attempt belongs to another contract.

A check may declare `inputs`, the files its result depends on. `verdict run` records a digest of them in the observation (`inputs_digest`), and does not run a check whose newest evidence for the contract and environment is a pass with the same digest. It records that observation again as new evidence for the new files, with `reused_from` naming the evidence of the run that ran the check, and the verdict has a limitation naming the checks that were not run. Inputs are declared by the contract's author, not observed ([inputs and reuse](cli.md#inputs-and-reuse)).

## Verdicts

A verdict judges one artifact in one environment. Only **fresh** evidence counts: evidence from the obligation's required producer, for the same artifact digest, whose producer reported an artifact match, collected in the same environment.

A run's verdict weighs the evidence that run recorded and no other, which includes the evidence it recorded for a check whose pass it reused: `verdict run` records its attempt, its evidence and its verdict together ([`POST /v1/runs`](server.md#recording-a-run)), all of them or none. A verdict asked for through `POST /v1/verdicts` weighs every fresh piece stored for the artifact.

Each obligation gets one state, by the first rule that applies:

1. no fresh evidence: `unknown`;
2. any fresh `fail`: `contradicted`;
3. no fresh `pass`, only `error` or `skip`: `unknown`;
4. any `error` or `skip`, partial coverage, or confidence below `min_confidence`: `inconclusive`;
5. otherwise: `supported`.

The decision looks only at mandatory obligations and never averages:

- any mandatory `contradicted`: `reject`;
- else any mandatory `unknown` or `inconclusive`: `gather_evidence` (the CLI calls it undecided);
- else: `accept`, with the accepted scope (artifact and environment) recorded.

A contract with no mandatory obligations cannot be judged. Every verdict records the evaluator version that produced it, and a verdict is for one contract version, artifact digest, evaluator version and environment: the same files judged on two machines get two verdicts, and each is read back by its environment. It stands until it is redone ([below](#revisions)). A verdict that a Postgres store issued before environments were recorded has an empty `environment_id`: it is listed by decision and takes outcomes, but no read by environment finds it. 

### Revisions

Use `verdict run --no-reuse` to check every selected contract again. If these files already have a decision in that environment, the new decision is a revision. A service with authentication requires `verdict:redo` for this operation.

A verdict can be wrong for a reason that has nothing to do with the files: a flaky test, a missing tool, a service that was down. Someone allowed to can then redo it: `verdict run --redo REASON` runs every check again on the same files in the same environment ([the command](cli.md#redoing-a-verdict), [the request](server.md#redoing-a-verdict)).

- Each redo is stored as a new revision of the verdict: the first verdict is revision 1, the next 2, and so on. A later revision records the verdict it replaced and the reason given.
- Earlier revisions stay stored, with the attempts and evidence of their runs. Records are insert-only, so a redo never changes or removes what an earlier run recorded.
- The newest revision is the one that counts, whatever it says. `run`, `show`, a merge gate and the service's reads of the verdict for an artifact in an environment all return it.
- On a service with credentials, redoing needs its own operation, `verdict:redo`, so that the callers whose work is judged cannot retry a reject until it turns into an accept.

### Verdicts by decision

`GET /v1/verdicts?tenant=T&decision_ref=D` lists the verdicts in organization `T` whose contract has an obligation with `decision_ref` exactly `D`, newest first: `limit` (1 to 1000, default 100) per page, and `before=<id>`, the smallest id of the previous page, for the next one. Each entry is `{"obligation_ids": [...], "verdict": {...}}`: the ids of the obligations citing `D`, and the verdict record exactly as `GET /v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact}/{environment}` returns it, so each obligation's state is read from `verdict.obligations`. A contract's own `decision_refs` list is not searched. An unknown decision is an empty list; an unknown parameter is a 400.

## Outcomes and the Boomerang Rate

Accepted work can come back later as a revert, a reopened ticket or a follow-up fix: a **boomerang**. An outcome records what happened to one accepted verdict:

- `boomerang`: it had to be corrected. `clean`: it was looked at later and held.
- A person records one with `verdict outcome VERDICT boomerang|clean [--cites TEXT] [--note TEXT]`, or `POST /v1/outcomes`. VERDICT is the number in the Verdict row (`1` for `#1`). Only accepted verdicts have outcomes; the stores refuse any other.
- Outcomes are insert-only: a label cannot be withdrawn, and a later `clean` does not cancel an earlier `boomerang`. Each keeps who recorded it (the CLI records `local`/`oss-verdict-cli`, a service with credentials records `verdict` and the token's caller, and traces record `verdict-server`/`trace`) and what it cites. Sending the same `outcome` command again replays the first request and records nothing new.
- A trace records one by itself, when the service [reads traces](#traces) on Postgres:
  - The event is a `verdict.correction` with `post_acceptance` set to `true` (a boolean, or the string `true`), in a span with a thread (`verdict.thread.id`, else `gen_ai.conversation.id`).
  - It becomes a boomerang on the latest accepted verdict, issued at or before the event, under the same contract version and for the same files that an attempt recorded on that thread gave evidence for. A verdict that was [redone](#revisions) is passed over: only its newest revision can take the boomerang, when it accepts.
  - A run records its agent's thread with `verdict run --trace-thread ID` (or `$OSS_VERDICT_TRACE_THREAD`), and it must record to the service that reads the traces (`--server`, or that service's Postgres, with its URL in `$OSS_VERDICT_STORE` so that its password is not on a command line). The thread is recorded only when the run records an attempt: a reprinted verdict keeps the thread of the run that made it.
  - Without `--trace-thread`, the attempt records the contract's `thread`, which never matches a trace thread.
  - A thread that matches accepted work in more than one organization links nothing, and neither does a correction with no match. Each is logged with the reason once per service run, and not retried until the service restarts.
  - Each event records at most once across all organizations.
  - The correction's time comes from the agent's clock and the verdict's from the store's, so skew between them can move or lose a link.

The **Boomerang Rate** is the share of accepted work with a reported correction. The CLI shows the complementary percentage, labeled **No correction report**. Both calculations include work without follow-up. One piece of work is one set of files accepted under one contract version, however many environments accepted it, and it came back if any of those verdicts has a boomerang. Of a verdict that was [redone](#revisions), only the newest revision is read: files whose accept was redone into a reject are not accepted work, and the outcomes recorded on a replaced revision stay stored but are not counted.

- `verdict rate` counts the latest 50 accepted file sets by default. The rate is the fraction with a reported correction. The report lists a verdict for each file set that came back. An empty sample has no rate.
- Age starts at the earliest acceptance that still counts for those files and that contract version across environments. The report shows age now, age at the last clean check for work without a correction, and age at the first correction report for work that came back. Each range uses the lowest and highest age in that group.
- The time since acceptance increases while the recorded checks stay fixed. A clean check on day two gives evidence for day two. It cannot establish that the work held through day nine.
- `--window-days D` selects the latest work at least D days old. Younger work stays pending even when it already has a correction. There is no expiry. The JSON and HTTP responses include both the current sample in `so_far` and the age-filtered sample at the top level (default seven days).
- The rate says whether the service answering links trace corrections itself. Boomerangs that another service linked into the same store count either way.

Read it with `verdict rate` or `GET /v1/metrics/boomerang-rate`. To compare models, harnesses or kinds of work, `verdict rate --by model` counts attempts instead: accepted, rejected, come back and what they cost, per label ([counting attempts by label](cli.md#counting-attempts-by-label)).

## Compared with trace and eval tools

Trace tools show what happened in a run, and eval tools score an output. verdict ties each verdict to one artifact and allows `unknown` as an answer.

### Follow-up at a specific age

The Boomerang Rate counts all recorded corrections for the selected work. The follow-up report uses the same accepted files and a specific age.

- **Corrected.** The store recorded a correction by the end of the period. A later positive result cannot cancel it.
- **Held.** A person recorded a clean outcome at or after the end of the period. There was no recorded correction in that period.
- **Unknown.** There is insufficient information. A clean outcome before the end of the period is insufficient.

For example, a correction on day 31 counts in the Boomerang Rate. It does not count as a correction in the 30-day report. The report uses the time when the store recorded each outcome. A report with `--window-days 0` uses all outcomes to date. Work that is too recent stays pending.

Coverage is the fraction with a known outcome. The lower bound counts verified successes only. The upper bound includes unknown outcomes as possible successes. This range shows the effect of missing information. It is not a statistical confidence interval. If there is no eligible work, the three fractions are null.

### Correction history

`rate` also reports all correction records for the organization, regardless of the time window, last-N limit or later revisions. Each report counts once. Two repairs of the same accepted verdict count as two reports on one acceptance. The counts distinguish manual reports, including repair declarations, from corrections recorded through traces. These are reports about accepted work. They do not establish that the work shipped or that a fix succeeded.

For example, a correction on verdict 12 stays in history when a recheck replaces verdict 12. The new verdict has its own outcomes. A rejection removes the files from the current accepted group unless another environment still accepts them.

## Traces

`verdict-server` follows the OpenTelemetry spans an OTel Collector writes to ClickHouse and keeps one deduplicated fact per span in Postgres. Set `OSS_VERDICT_CLICKHOUSE_URL` to turn it on ([settings](server.md#traces)). Then `GET /v1/traces/threads/{thread}`, or `verdict traces THREAD`, shows what a thread did: its spans, its model calls with tokens and cost, the checks its spans report, and events such as corrections after acceptance. Traces describe the work; verdicts still come only from checks and posted evidence.

Nothing here needs a particular agent or platform:

- Spans arrive over OTLP through any OTel Collector, using its standard ClickHouse exporter.
- Model calls follow the [GenAI semantic conventions](https://opentelemetry.io/docs/specs/semconv/gen-ai/): a span whose `gen_ai.operation.name` is `chat`, `text_completion` or `generate_content` (or, with no operation name, a `chat {model}` span name), with `gen_ai.request.model` or `gen_ai.response.model` and `gen_ai.usage.*` tokens.
- The thread is `gen_ai.conversation.id`, the conventions' own conversation id, unless a span carries `verdict.thread.id`.
- A few things have no OpenTelemetry convention yet: a key that makes a retried call count once, cost, check results, and acceptance and correction events. For these verdict reads its own optional attributes ([the list](attributes.md)). Without them, each span counts as its own call, cost shows as unknown, and no checks or corrections are listed.
- A retried call counts once, with the usage of the attempt that reported it (a failed first attempt usually reports none).

Spans are read in the order they ended, so a span that ran for hours is read once it ends. Each read starts the overlap (`OSS_VERDICT_TRACE_OVERLAP_SECS`, 10 minutes by default) before the end of the last span read, to catch spans that reach ClickHouse late. A span that lasted longer than `OSS_VERDICT_TRACE_MAX_SPAN_SECS` (a day by default) may be missed. A row that cannot be read, or a span or event whose data Postgres refuses, is logged as not stored and passed rather than read again forever; the rest of that span is stored all the same. A NUL character, which Postgres cannot store, becomes U+FFFD. Any other failure, of ClickHouse or of Postgres, stops that read, and the next one starts again from the last page it saved. A read that runs out of time part way through a backlog keeps what it saved, and the next carries on. `GET /v1/traces/status` shows whether the service is reading traces, when a read last read everything there was, how far behind it is, its last error, and whether reading has stalled or stopped.

If you already send GenAI spans to a tracing tool, the Collector can send the same stream to verdict too. There is no vendor integration or endorsement.

```
agent / check runner --OTLP--> OTel Collector --> ClickHouse (raw traces)
                                                      |
                                    read-only reader  v
verdict server <--> Postgres (deduplicated trace facts)
```

ClickHouse holds the raw OTel data, and verdict only reads it.

### Deduplication

The OTel Collector delivers at least once, so ClickHouse can hold the same span more than once. verdict turns that into one fact per span:

- Spans are identified by trace id and span id. A redelivery with the same canonical payload is a no-op. A different payload under the same identity is **quarantined**: the first fact stays, and the conflicting payload is kept for inspection, once.
- Span events have no native id, so each gets a stable id from its span, its name and its `verdict.idempotency_key`, or its time when there is no key.
- Model calls are counted by `verdict.idempotency_key`, so a retry that arrives as a new span counts once. A call without a key counts once per span.

## Requests

Writes take JSON. A malformed body, including one sent without `Content-Type: application/json`, is a 400 that says what is wrong, and its Idempotency-Key stays free for the corrected request. Text cannot contain NUL characters (Postgres cannot store them), so a NUL in a body, or `%00` in a path or query, is a 400 on every store.

## Tenancy

Each organization runs its own verdict. Contracts, attempts, artifacts, evidence and verdicts also carry the organization as `tenant_id` (what the CLI's `--tenant` names), and every reference between them includes it. The acting principal on each write (`principal_issuer`, `principal_subject`) comes from the token on a service with [credentials](server.md#authentication): `verdict` and the credential's `caller_id`, whatever the request says. A local store, or a service started with `OSS_VERDICT_AUTH=none`, records it as given, unverified, except that only a credential records the issuer `verdict`. Records written before credentials were turned on keep their unverified principals.
