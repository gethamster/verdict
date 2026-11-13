-- An attempt can say what kind of work it was, what it cost and how long it
-- took, beside its model and harness. A verdict a run issued names the
-- attempt the run recorded, so attempts can be counted by how they were
-- judged.
--
-- The columns are nullable and have no default: existing rows read as
-- having none, and adding them does not rewrite or update the rows, so the
-- insert-only triggers stay in place and are not fired.
ALTER TABLE oss_verdict.attempts
    ADD COLUMN kind          TEXT,
    ADD COLUMN cost_usd      DOUBLE PRECISION,
    ADD COLUMN duration_secs DOUBLE PRECISION;

ALTER TABLE oss_verdict.attempts
    ADD CONSTRAINT attempts_cost_usd_shape
        CHECK (cost_usd IS NULL OR (cost_usd >= 0 AND cost_usd < 'Infinity')),
    ADD CONSTRAINT attempts_duration_secs_shape
        CHECK (duration_secs IS NULL OR (duration_secs >= 0 AND duration_secs < 'Infinity'));

ALTER TABLE oss_verdict.verdicts ADD COLUMN attempt_id TEXT;

CREATE INDEX attempts_started_idx ON oss_verdict.attempts (tenant_id, started_at);
CREATE INDEX verdicts_attempt_idx ON oss_verdict.verdicts (tenant_id, attempt_id);
