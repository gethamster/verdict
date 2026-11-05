-- What happened to accepted work afterwards; the same table as the Postgres
-- store's migration 0011.
CREATE TABLE outcomes (
    id                INTEGER PRIMARY KEY,
    tenant_id         TEXT    NOT NULL,
    verdict_id        INTEGER NOT NULL,
    label             TEXT    NOT NULL CHECK (label IN ('boomerang', 'clean')),
    source            TEXT    NOT NULL CHECK (source IN ('manual', 'trace')),
    cites             TEXT,
    note              TEXT,
    trace_event_id    TEXT,
    principal_issuer  TEXT    NOT NULL,
    principal_subject TEXT    NOT NULL,
    recorded_at       TEXT    NOT NULL,
    CONSTRAINT outcomes_trace_needs_event CHECK ((source = 'trace') = (trace_event_id IS NOT NULL)),
    CONSTRAINT outcomes_event_once UNIQUE (tenant_id, trace_event_id),
    FOREIGN KEY (tenant_id, verdict_id) REFERENCES verdicts (tenant_id, id)
);

CREATE INDEX outcomes_verdict_idx ON outcomes (tenant_id, verdict_id);

CREATE TRIGGER outcomes_no_update BEFORE UPDATE ON outcomes
BEGIN SELECT RAISE(ABORT, 'UPDATE on outcomes is not allowed (insert-only)'); END;
CREATE TRIGGER outcomes_no_delete BEFORE DELETE ON outcomes
BEGIN SELECT RAISE(ABORT, 'DELETE on outcomes is not allowed (insert-only)'); END;
