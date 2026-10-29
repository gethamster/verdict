# Architecture (M1)

```
Adam / OpenShell proxy / check runner --OTLP--> OTel Collector --clickhouse exporter--> ClickHouse otel_traces, otel_logs
oss-verdict-server --sqlx--> Postgres (own database, schema oss_verdict: eval_contracts, check_runs, idempotency_keys)
oss-verdict-server --OtelReader (read-only, M2)--> ClickHouse
```

- **schema** (pure) holds the names and the digest. The contract digest is `sha256:` plus hex of SHA-256(`"supabuild.eval-contract"` ‖ 0x00 ‖ JCS({digest_version:1, contract:{tenant, project, thread, version, checks, decision_refs, content_hashes}})). Duplicate JSON keys are rejected. The domain tag doesn't depend on the repo name, so a rename doesn't change digests.
- **store** has `Store` (Postgres, plus MemStore for tests) and `OtelReader` (a ClickHouse stub). Contracts are unique on (tenant, project, thread, version). Triggers make contracts and check runs insert-only.
- **server** exposes `/health` (store ping and migration version) and `/v1/contracts` (freeze and get, both 501 stubs). It adds request IDs and the Idempotency-Key layer.
- Non-goals for M1: scoring (M5), labels (M4), the contract runner (M3), span ingest endpoints, an own trace store, Langfuse, a vector DB.
