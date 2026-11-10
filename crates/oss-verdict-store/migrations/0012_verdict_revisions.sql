-- A verdict can be redone: the checks run again for the same contract, files
-- and environment, and the result is stored as a new revision that names the
-- verdict it revises and why. Earlier revisions stay, since verdicts are
-- insert-only, and the newest revision is the one that counts.
--
-- Every existing verdict is revision 1 and revises nothing. Adding a column
-- with a constant default does not rewrite or update the rows, so the
-- insert-only trigger stays in place and is not fired.
ALTER TABLE oss_verdict.verdicts
    ADD COLUMN revision    INTEGER NOT NULL DEFAULT 1,
    ADD COLUMN revises     BIGINT,
    ADD COLUMN redo_reason TEXT;

-- Only a revision after the first revises one, in its own organization, and
-- says why.
ALTER TABLE oss_verdict.verdicts
    ADD CONSTRAINT verdicts_revision_shape CHECK (
        revision >= 1
        AND (revision = 1) = (revises IS NULL)
        AND (revises IS NULL) = (redo_reason IS NULL)),
    ADD CONSTRAINT verdicts_revises_fkey
        FOREIGN KEY (tenant_id, revises) REFERENCES oss_verdict.verdicts (tenant_id, id);

-- One verdict per revision: of two runs redoing the same verdict at once,
-- only one can store the next revision.
ALTER TABLE oss_verdict.verdicts DROP CONSTRAINT verdicts_identity;
ALTER TABLE oss_verdict.verdicts
    ADD CONSTRAINT verdicts_identity UNIQUE
    (contract_id, contract_version, artifact_digest, evaluator_version, environment_id, revision);
