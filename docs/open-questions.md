# Open questions (copied from oss-evals-m1-plan.md §8, 28 Oct 2026) <!-- rename:keep: source doc filename -->

- Who emits model-usage spans: OpenShell proxy or Adam (blocks M2 real data).
- Subscription vs API key; `CLAUDE_CODE_OAUTH_TOKEN` through proxy.
- How Adam emits interruption/acceptance/correction/shim events; shim mechanism doesn't exist yet.
- Storage for oss-verdict tables (D-A) — sqlx convention vs ClickHouse.
- OTel tables in ClickHouse (Signals' table is custom).
- Engineer brief approval (Eyal).
- Horizon exact definition (port sdlc-bench horizon.py).
- Max's Oct 28 update local only; cloud date.
- New: retention collision option (§2); oss-rsi name; ClickStack MCP scope; one oss-verdict per tenant or multi-tenant; auth between oss-dashboard and oss-verdict; consent gating for oss-rsi export; foundry vs production tenant for oss-verdict' own dev telemetry.

Since then: storage is settled (Postgres for own tables, ClickHouse for raw OTel only, Eyal, Oct 29). The repo name is being chosen.

Scaffold-level OPEN items: GenAI semconv version pin, cached-token attribute name, prefix for unprefixed check/event attributes, `team.id` as tenant key, ClickStack image, ClickHouse version, raw TTL, license, bootstrap contract-freeze location (plan §7).
