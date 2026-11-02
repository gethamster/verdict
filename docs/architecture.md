# Architecture (M1 + M2)

```
Adam / OpenShell proxy / check runner --OTLP--> OTel Collector --clickhouse exporter--> ClickHouse otel_traces, otel_logs
oss-verdict-server --sqlx--> Postgres (own database, schema oss_verdict: eval_contracts, check_runs, idempotency_keys,
                                        span_facts, event_facts, *_conflicts, ingest_checkpoints)
oss-verdict ClickHouseOtelReader (read-only) --> ClickHouse --> canonical FactStore (dedup) --> Postgres
```

## M2: canonical dedup layer

Raw OTel in ClickHouse is at-least-once and MergeTree (no dedup). The service
reads it through `ClickHouseOtelReader` and builds exactly-once canonical state
in Postgres via `FactStore` (`crates/oss-verdict-store`):
- Spans dedup on `(trace_id, span_id)` into `span_facts` (insert-only). A
  redelivery with the same canonical payload hash is a no-op; a **conflicting**
  payload on the same identity is **quarantined** in `span_fact_conflicts`,
  never `argMax`-overwritten.
- Semantic events get a stable `event_id` (OTel span events have no native id;
  see `docs/supabuild-attributes.md`) into `event_facts`, same quarantine rule.
- Model-call count is `uniqExact(idempotency_key)`, so a retried attempt that
  arrives as two span ids counts once.
- `ingest_checkpoints` holds a per-source watermark; the reader rescans a
  `watermark - overlap` window so late/out-of-order spans within raw retention
  are not missed, and the insert-only facts make the overlap idempotent.

Migration `0004_dedup_facts.sql` adds these tables. This raises
`migration_version` to 4; the frozen `c5` oracle was re-frozen from 3 to 4 at
the M2 gate (code-owner approved) — see `docs/open-questions.md`.

- **schema** (pure) holds the names and the digest. The contract digest is `sha256:` plus hex of SHA-256(`"supabuild.eval-contract"` ‖ 0x00 ‖ JCS({digest_version:1, contract:{tenant, project, thread, version, checks, decision_refs, content_hashes}})). Duplicate JSON keys are rejected. The domain tag doesn't depend on the repo name, so a rename doesn't change digests.
- **store** has `Store` (Postgres, plus MemStore for tests) and `OtelReader` (a ClickHouse stub). Contracts are unique on (tenant, project, thread, version). Triggers make contracts and check runs insert-only.
- **server** exposes `/health` (store ping and migration version) and `/v1/contracts` (freeze and get, both 501 stubs). It adds request IDs and the Idempotency-Key layer.
- Non-goals for M1: scoring (M5), labels (M4), the contract runner (M3), span ingest endpoints, an own trace store, Langfuse, a vector DB.
