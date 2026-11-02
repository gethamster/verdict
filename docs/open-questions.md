# Open questions (copied from oss-evals-m1-plan.md §8, 28 Oct 2026) <!-- rename:keep: source doc filename -->

- Who emits model-usage spans: OpenShell proxy or Adam (blocks M2 real data).
- Subscription vs API key; `CLAUDE_CODE_OAUTH_TOKEN` through proxy.
- How Adam emits interruption/acceptance/correction/shim events; shim mechanism doesn't exist yet.
- Storage for oss-verdict tables (D-A) — sqlx convention vs ClickHouse.
- OTel tables in ClickHouse (Signals' table is custom).
- Engineer brief approval (Eyal).
- Horizon exact definition (port sdlc-bench horizon.py).
- Max's Oct 28 update local only; cloud date.
- New: retention collision option (§2); oss-rsi name; ClickStack MCP scope; one oss-verdict per tenant or multi-tenant; auth between oss-dashboard and oss-verdict; consent gating for oss-rsi export; development vs production tenant for oss-verdict's own telemetry.

Since then: storage is settled (Postgres for own tables, ClickHouse for raw OTel only, Eyal, Oct 29). The repo name is being chosen.

Scaffold-level OPEN items: GenAI semconv version pin, cached-token attribute name, prefix for unprefixed check/event attributes, `team.id` as tenant key, ClickStack image, ClickHouse version, raw TTL, bootstrap contract-freeze location (plan §7).

## M2 (collector round-trip + dedup layer, 30 Oct 2026)

Settled by running the real stack (native Postgres + ClickHouse 26.11 +
otelcol-contrib v0.164.0, clickhouse exporter) on a Docker-less box:
- The clickhouse exporter stores an **array attribute as a JSON string**
  (`supabuild.shims` → `["shim_a","shim_b"]`) in `Map(String,String)`.
- Semantic events arrive as **span events** in the `Events.*` nested arrays of
  `otel_traces` (no `EventName` column on traces).

New / raised OPEN:
- **c5 migration-version collision (re-frozen at the M2 gate).** The M2 card
  requires a 4th migration (`0004_dedup_facts.sql`, the Postgres dedup tables),
  so `PgStore::migration_version()` is now `4`. The frozen contract test
  `contract/tests/c5_migrations.rs` previously pinned `Some(3)`, so the
  DB-backed `--ignored` run failed on that assertion. Resolved: the code owner
  approved re-freezing the oracle to `Some(4)` and `MANIFEST.sha256` was
  regenerated — the only contract change for M2.
- **Dedup key: trace/span id vs `supabuild.idempotency_key`.** `fixtures/README`
  and the frozen `c6` shape test treat the idempotency key as the dedup key
  ("sent twice, count once"), encoded as two `chat` spans with *different* span
  ids sharing one key. The later `openshell-usage-spans.md` and plan §3a (D-C)
  say the idempotency key is *not* a reliable attempt id and the canonical dedup
  must be by **trace id + span id** (no silent `argMax`). M2 reconciles this:
  storage dedups on `(trace_id, span_id)`; model-call *count* is
  `uniqExact(idempotency_key)` so a retried attempt arriving as two span ids
  still counts once. Which emitter behaviour is real (does a retry reuse the
  span id or mint a new one?) is **OPEN** and decides whether the two paths ever
  disagree.
- **Collector version.** AGENTS/compose pin exporter **v0.164.1**; the release
  mirror on this box only had **v0.164.0**. The real round-trip ran on v0.164.0;
  the exporter columns we depend on are identical. Re-pin once v0.164.1 is
  reachable. **OPEN.**
- **Overlap/watermark sizing.** `ingest_checkpoints.overlap_nanos` must exceed
  the worst-case span lateness within raw retention; the concrete value is tied
  to the still-**OPEN** raw TTL.
- `supabuild.event.id`: proposed new attribute (see `docs/supabuild-attributes.md`).

## M3 (contracts and checks, 2 Nov 2026)

- **Tenant key is the organization.** The M3 tables (`attempts`, `artifacts`,
  `evidence`, `verdicts`) carry `tenant_id` meaning the **organization**. Nothing
  is keyed on email or on `team.id`. This supersedes OQ-10's "commit to no tenant
  boundary": the organization is the boundary. The older `team.id`-as-tenant
  **OPEN** still stands only for the pre-M3 OTel-derived tables (`span_facts`,
  `event_facts`), which are untouched here.
- **Acting principal is recorded but NOT verified. OPEN.** Each M3 write records
  the acting principal verbatim as two columns, `principal_issuer` and
  `principal_subject`, taken straight from the write request. The service does
  **not** verify them. Ed25519 session-proof verification is a later milestone;
  until it lands, these columns are a self-asserted claim, not an authenticated
  identity, and must not be treated as authorization. No verification is faked.
- **c5 migration-version collision (re-frozen at the M3 gate).** M3 adds
  migrations `0005`–`0009`, so `migration_version()` is now `9`. The frozen
  `contract/tests/c5_migrations.rs` still pins `Some(4)` and so fails under
  `--ignored` until the reviewer re-freezes the oracle `4 -> 9` and regenerates
  `MANIFEST.sha256`, exactly as M2 re-froze `3 -> 4`. The implementing session
  does not touch `contract/`.
