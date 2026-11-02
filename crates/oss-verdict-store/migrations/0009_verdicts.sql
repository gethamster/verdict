-- Verdict: a structured decision justified by obligation-level evidence. The
-- evaluator endpoint is the only writer here; producers cannot reach these
-- tables through the evidence path. A Verdict is unique per (contract_id,
-- contract_version, artifact_digest, evaluator_version). Both tables are
-- insert-only.
-- artifact_digest is not a foreign key to artifacts: a verdict may be issued
-- for a digest no evidence has registered yet (the result is gather_evidence).
-- A Verdict is tenant-scoped: its contract reference is composite on
-- (tenant_id, contract_id) so a verdict in one organization can never bind
-- another organization's contract. The (tenant_id, id) unique key lets the
-- per-obligation rows reference their verdict within the same organization.
CREATE TABLE oss_verdict.verdicts (
    id                    BIGSERIAL   PRIMARY KEY,
    contract_id           BIGINT      NOT NULL,
    contract_version      INTEGER     NOT NULL,
    artifact_digest       TEXT        NOT NULL,
    evaluator_version     TEXT        NOT NULL,
    decision              TEXT        NOT NULL CHECK (decision IN
                              ('accept','reject','gather_evidence','needs_clarification','blocked')),
    accepted_scope        JSONB,                           -- set exactly when decision = accept
    limitations           TEXT[]      NOT NULL DEFAULT '{}',
    next_action           TEXT,
    runner_id             TEXT        NOT NULL,
    tenant_id             TEXT        NOT NULL,            -- organization (tenant key)
    principal_issuer      TEXT        NOT NULL,            -- stored verbatim, unverified
    principal_subject     TEXT        NOT NULL,            -- stored verbatim, unverified
    issued_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT verdicts_identity
        UNIQUE (contract_id, contract_version, artifact_digest, evaluator_version),
    CONSTRAINT verdicts_tenant_id_key UNIQUE (tenant_id, id),
    CONSTRAINT verdicts_scope_iff_accept
        CHECK ((decision = 'accept') = (accepted_scope IS NOT NULL)),
    FOREIGN KEY (tenant_id, contract_id)
        REFERENCES oss_verdict.eval_contracts (tenant_id, id)
);

-- One row per obligation weighed: its state, the evidence ids weighed, and a
-- short evidence-linked reason. Normalized, not a JSON blob, so
-- "which obligation was unknown, with which evidence" is queryable.
-- Carries the organization (tenant key) and references its verdict by the
-- composite (tenant_id, verdict_id), so a per-obligation row can never be
-- attached to another organization's verdict.
CREATE TABLE oss_verdict.verdict_obligations (
    id                    BIGSERIAL   PRIMARY KEY,
    verdict_id            BIGINT      NOT NULL,
    tenant_id             TEXT        NOT NULL,            -- organization (tenant key)
    obligation_id         TEXT        NOT NULL,
    state                 TEXT        NOT NULL CHECK (state IN
                              ('supported','contradicted','unknown','inconclusive')),
    evidence_ids          BIGINT[]    NOT NULL DEFAULT '{}',
    reason                TEXT,
    FOREIGN KEY (tenant_id, verdict_id)
        REFERENCES oss_verdict.verdicts (tenant_id, id)
);

CREATE INDEX verdict_obligations_verdict_idx
    ON oss_verdict.verdict_obligations (verdict_id);

CREATE TRIGGER verdicts_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.verdicts
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
CREATE TRIGGER verdict_obligations_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.verdict_obligations
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
