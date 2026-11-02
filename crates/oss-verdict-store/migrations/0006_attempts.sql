-- M3: Attempt (harness §7.1) — one bounded effort to satisfy a contract with a
-- specific model, configuration, tools and environment. Canonical registration
-- of what is otherwise reconstructable from the thread's spans. Insert-only.
--
-- tenant_id is the organization (the tenant key). principal_issuer /
-- principal_subject record the acting principal verbatim from the write request;
-- they are NOT verified here (Ed25519 session-proof verification is a later
-- milestone — see docs/open-questions.md). All tables live in schema
-- oss_verdict only, never System's.
-- The attempt id is caller-supplied and only unique within an organization, so
-- the PRIMARY KEY is (tenant_id, id): two organizations may legitimately use the
-- same attempt id and must stay separate. Evidence references an attempt by this
-- composite key so one organization's evidence can never bind another's attempt.
CREATE TABLE oss_verdict.attempts (
    id                    TEXT        NOT NULL,           -- caller-supplied attempt id
    thread_id             TEXT        NOT NULL,
    contract_id           BIGINT      NOT NULL,
    tenant_id             TEXT        NOT NULL,           -- organization (tenant key)
    project_id            TEXT        NOT NULL,
    principal_issuer      TEXT        NOT NULL,           -- stored verbatim, unverified
    principal_subject     TEXT        NOT NULL,           -- stored verbatim, unverified
    model_provider        TEXT,
    model_version         TEXT,
    generation_settings   JSONB,
    toolset_version       TEXT,
    shim_policy_version   TEXT,
    active_shims          TEXT[]      NOT NULL DEFAULT '{}',
    environment_id        TEXT,
    input_artifact_digest TEXT,
    budget                JSONB,
    started_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    -- Evidence references (tenant_id, id, contract_id) so it can only cite an
    -- attempt made against the same contract.
    CONSTRAINT attempts_contract_key UNIQUE (tenant_id, id, contract_id),
    FOREIGN KEY (tenant_id, contract_id)
        REFERENCES oss_verdict.eval_contracts (tenant_id, id)
);

CREATE INDEX attempts_thread_idx ON oss_verdict.attempts (thread_id);

CREATE TRIGGER attempts_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.attempts
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
