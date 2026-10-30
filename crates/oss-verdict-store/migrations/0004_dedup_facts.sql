-- Canonical dedup layer for at-least-once OTel delivery (M2 card).
--
-- Raw spans live in ClickHouse (otel_traces, exporter-managed, MergeTree with
-- no dedup). These Postgres tables are the service's own canonical state: one
-- row per span identity (trace_id, span_id) and one row per semantic event
-- (stable event_id). A redelivered identical payload is a no-op; a payload that
-- conflicts on the same identity is quarantined, never silently overwritten
-- (no argMax). Incremental extraction tracks a watermark per source so rescans
-- can overlap within raw retention without double-counting.
--
-- All tables live in schema oss_verdict only, never System's.

-- One canonical fact per span identity. Insert-only: a true redelivery is a
-- no-op (ON CONFLICT DO NOTHING), a conflicting payload goes to the quarantine
-- table instead of mutating this row.
CREATE TABLE oss_verdict.span_facts (
    trace_id              TEXT        NOT NULL,
    span_id               TEXT        NOT NULL,
    payload_hash          TEXT        NOT NULL, -- sha256 of the canonical payload
    service_name          TEXT        NOT NULL DEFAULT '',
    span_name             TEXT        NOT NULL DEFAULT '',
    parent_span_id        TEXT        NOT NULL DEFAULT '',
    is_model_call         BOOLEAN     NOT NULL DEFAULT false,
    -- extracted supabuild.* / gen_ai.* / local attributes (typed where known)
    thread_id             TEXT,
    run_id                TEXT,
    step_id               TEXT,
    agent_role            TEXT,
    team_id               TEXT, -- OPEN: team.id as tenant key unconfirmed
    project_id            TEXT,
    model                 TEXT,
    input_tokens          BIGINT,
    output_tokens         BIGINT,
    cached_tokens         BIGINT, -- OPEN: cached-token attribute name
    cost_usd              DOUBLE PRECISION,
    cost_source           TEXT,
    contract_id           TEXT,
    check_id              TEXT,
    verdict               TEXT,
    confidence            DOUBLE PRECISION,
    idempotency_key       TEXT,
    start_unix_nano       BIGINT,
    end_unix_nano         BIGINT,
    first_seen_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (trace_id, span_id)
);

CREATE INDEX span_facts_thread_idx ON oss_verdict.span_facts (thread_id);
-- Model-call counting dedups on supabuild.idempotency_key (uniqExact), since a
-- retried attempt may arrive as two distinct span ids sharing one key.
CREATE INDEX span_facts_model_call_idx
    ON oss_verdict.span_facts (idempotency_key) WHERE is_model_call;

-- One canonical fact per semantic event. OTel span events have no native id,
-- so event_id is a stable hash of (trace_id, span_id, event_name,
-- idempotency_key) computed in the schema/store, independent of array order.
CREATE TABLE oss_verdict.event_facts (
    event_id              TEXT        PRIMARY KEY,
    trace_id              TEXT        NOT NULL,
    span_id               TEXT        NOT NULL,
    event_name            TEXT        NOT NULL,
    payload_hash          TEXT        NOT NULL,
    thread_id             TEXT,
    team_id               TEXT,
    project_id            TEXT,
    episode_id            TEXT,
    event_type            TEXT,   -- the event's `type` attribute
    actor                 TEXT,
    head_commit           TEXT,
    contract_id           TEXT,
    cites                 TEXT,
    post_acceptance       BOOLEAN,
    digest                TEXT,
    author_model          TEXT,
    idempotency_key       TEXT,
    time_unix_nano        BIGINT,
    first_seen_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT event_facts_identity UNIQUE (trace_id, span_id, event_name, idempotency_key)
);

CREATE INDEX event_facts_thread_idx ON oss_verdict.event_facts (thread_id);

-- Quarantine: a span identity that was already recorded with a different
-- payload. Kept and visible; the first-seen fact stays authoritative.
CREATE TABLE oss_verdict.span_fact_conflicts (
    id                    BIGSERIAL   PRIMARY KEY,
    trace_id              TEXT        NOT NULL,
    span_id               TEXT        NOT NULL,
    existing_payload_hash TEXT        NOT NULL,
    conflicting_payload_hash TEXT     NOT NULL,
    conflicting_payload   JSONB       NOT NULL,
    quarantined_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX span_fact_conflicts_identity_idx
    ON oss_verdict.span_fact_conflicts (trace_id, span_id);

CREATE TABLE oss_verdict.event_fact_conflicts (
    id                    BIGSERIAL   PRIMARY KEY,
    event_id              TEXT        NOT NULL,
    existing_payload_hash TEXT        NOT NULL,
    conflicting_payload_hash TEXT     NOT NULL,
    conflicting_payload   JSONB       NOT NULL,
    quarantined_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX event_fact_conflicts_event_idx
    ON oss_verdict.event_fact_conflicts (event_id);

-- Incremental extraction watermark, one row per source (e.g. a ClickHouse
-- otel_traces reader). The reader rescans [watermark - overlap, now] so
-- out-of-order and late spans within raw retention are not missed; the
-- insert-only facts above make the overlap idempotent.
CREATE TABLE oss_verdict.ingest_checkpoints (
    source                TEXT        PRIMARY KEY,
    watermark_unix_nano   BIGINT      NOT NULL DEFAULT 0,
    overlap_nanos         BIGINT      NOT NULL DEFAULT 0,
    spans_seen            BIGINT      NOT NULL DEFAULT 0,
    events_seen           BIGINT      NOT NULL DEFAULT 0,
    conflicts_seen        BIGINT      NOT NULL DEFAULT 0,
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Facts and quarantine are insert-only (an update would hide a conflict).
-- Checkpoints are intentionally mutable (the watermark advances), so no trigger.
CREATE TRIGGER span_facts_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.span_facts
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
CREATE TRIGGER event_facts_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.event_facts
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
CREATE TRIGGER span_fact_conflicts_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.span_fact_conflicts
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
CREATE TRIGGER event_fact_conflicts_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.event_fact_conflicts
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
