-- What happened to accepted work afterwards. A `boomerang` says accepted work
-- had to be corrected; `clean` says it was looked at later and held. Labels
-- come from a person (`manual`) or from a trace event (`trace`), such as a
-- correction marked as coming after acceptance. Only accepted verdicts take
-- outcomes (the stores check this on insert). Each outcome belongs to its
-- verdict's organization, and a trace event labels at most one verdict across
-- all organizations. Insert-only.
CREATE TABLE oss_verdict.outcomes (
    id                    BIGSERIAL   PRIMARY KEY,
    tenant_id             TEXT        NOT NULL,
    verdict_id            BIGINT      NOT NULL,
    label                 TEXT        NOT NULL CHECK (label IN ('boomerang', 'clean')),
    source                TEXT        NOT NULL CHECK (source IN ('manual', 'trace')),
    cites                 TEXT,
    note                  TEXT,
    trace_event_id        TEXT,
    principal_issuer      TEXT        NOT NULL,            -- stored verbatim, unverified
    principal_subject     TEXT        NOT NULL,            -- stored verbatim, unverified
    recorded_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT outcomes_trace_needs_event CHECK ((source = 'trace') = (trace_event_id IS NOT NULL)),
    CONSTRAINT outcomes_event_once UNIQUE (trace_event_id),
    FOREIGN KEY (tenant_id, verdict_id) REFERENCES oss_verdict.verdicts (tenant_id, id)
);

CREATE INDEX outcomes_verdict_idx ON oss_verdict.outcomes (tenant_id, verdict_id);

CREATE TRIGGER outcomes_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.outcomes
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();

-- Linking reads the corrections first stored since its last pass.
CREATE INDEX event_facts_corrections_idx ON oss_verdict.event_facts (first_seen_at)
    WHERE event_name = 'supabuild.correction' AND post_acceptance;
