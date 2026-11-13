-- oss-verdict own tables live in their own schema, never System's.
-- Create the schema only when missing so a least-privilege role whose
-- oss_verdict schema was pre-created needs no CREATE privilege on the database.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = 'oss_verdict') THEN
        CREATE SCHEMA oss_verdict;
    END IF;
END $$;

CREATE TABLE oss_verdict.eval_contracts (
    id            BIGSERIAL PRIMARY KEY,
    tenant_id     TEXT        NOT NULL, -- OPEN: team.id as tenant key unconfirmed
    project_id    TEXT        NOT NULL,
    thread_id     TEXT        NOT NULL,
    version       INTEGER     NOT NULL CHECK (version > 0),
    digest        TEXT        NOT NULL,
    author_model  TEXT        NOT NULL,
    checks        JSONB       NOT NULL,
    decision_refs TEXT[]      NOT NULL DEFAULT '{}',
    content_hashes JSONB      NOT NULL DEFAULT '{}'::jsonb,
    frozen_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT eval_contracts_identity UNIQUE (tenant_id, project_id, thread_id, version)
);

-- Insert-only: a new version is a new row.
CREATE FUNCTION oss_verdict.reject_mutation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION '% on %.% is not allowed (insert-only)', TG_OP, TG_TABLE_SCHEMA, TG_TABLE_NAME;
END $$;

CREATE TRIGGER eval_contracts_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.eval_contracts
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
