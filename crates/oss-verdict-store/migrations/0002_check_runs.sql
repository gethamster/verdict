CREATE TABLE oss_verdict.check_runs (
    id           BIGSERIAL PRIMARY KEY,
    contract_id  BIGINT      NOT NULL REFERENCES oss_verdict.eval_contracts (id),
    head_commit  TEXT        NOT NULL,
    check_id     TEXT        NOT NULL,
    verdict      TEXT        NOT NULL CHECK (verdict IN ('pass', 'fail', 'error', 'skip')),
    confidence   DOUBLE PRECISION,
    evidence_ref TEXT,
    runner_id    TEXT        NOT NULL,
    at           TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX check_runs_contract_commit ON oss_verdict.check_runs (contract_id, head_commit);

CREATE TRIGGER check_runs_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.check_runs
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
