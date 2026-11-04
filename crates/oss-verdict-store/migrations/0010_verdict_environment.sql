-- A verdict judges one artifact in one environment, so the environment is part
-- of its identity: the same files judged on two machines get two verdicts, and
-- one machine's verdict is never read back as another's.
--
-- Verdicts issued before this migration recorded no environment. Verdicts are
-- insert-only, so they are not rewritten: they keep a NULL environment, which
-- no lookup by environment matches. The NOT VALID check applies to every new
-- verdict without re-checking those rows.
ALTER TABLE oss_verdict.verdicts ADD COLUMN environment_id TEXT;

ALTER TABLE oss_verdict.verdicts
    ADD CONSTRAINT verdicts_environment_named
    CHECK (environment_id IS NOT NULL AND environment_id <> '') NOT VALID;

ALTER TABLE oss_verdict.verdicts DROP CONSTRAINT verdicts_identity;
ALTER TABLE oss_verdict.verdicts
    ADD CONSTRAINT verdicts_identity UNIQUE
    (contract_id, contract_version, artifact_digest, evaluator_version, environment_id);
