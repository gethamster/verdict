-- An attempt can say what kind of work it was, what it cost and how long it
-- took, and a verdict a run issued names the attempt the run recorded; the
-- same columns as the Postgres store's migration 0013. They are nullable, so
-- existing rows read as having none. Adding a column does not fire the
-- insert-only triggers.
ALTER TABLE attempts ADD COLUMN kind TEXT;
ALTER TABLE attempts ADD COLUMN cost_usd REAL
    CHECK (cost_usd IS NULL OR (cost_usd >= 0 AND cost_usd < 9e999));
ALTER TABLE attempts ADD COLUMN duration_secs REAL
    CHECK (duration_secs IS NULL OR (duration_secs >= 0 AND duration_secs < 9e999));

ALTER TABLE verdicts ADD COLUMN attempt_id TEXT;

CREATE INDEX attempts_started_idx ON attempts (tenant_id, started_at);
CREATE INDEX verdicts_attempt_idx ON verdicts (tenant_id, attempt_id);
