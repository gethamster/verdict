-- A verdict can be redone, as in the Postgres store's migration 0012: each
-- verdict gets a revision (existing ones are revision 1), a later revision
-- names the verdict it revises and why, and the identity key includes the
-- revision.
--
-- SQLite cannot change a table's UNIQUE constraint in place, so the table is
-- rebuilt. The migration runs in one transaction, where foreign keys cannot
-- be turned off, so their checks are deferred to its end instead: dropping
-- the old table leaves the rows of verdict_obligations and outcomes without
-- their verdicts for a moment, and copying every verdict back under its own
-- id restores them. The transaction commits only if no row is left without
-- its verdict. Those two tables refer to `verdicts` by name and are not
-- touched; neither are their triggers and indexes.
PRAGMA defer_foreign_keys = ON;

CREATE TABLE verdicts_before_0012 AS SELECT * FROM verdicts;

-- Dropping a table removes its rows without firing its triggers, and drops
-- its triggers and indexes with it.
DROP TABLE verdicts;

CREATE TABLE verdicts (
    id                INTEGER PRIMARY KEY,
    contract_id       INTEGER NOT NULL,
    contract_version  INTEGER NOT NULL,
    artifact_digest   TEXT    NOT NULL,
    environment_id    TEXT    NOT NULL CHECK (environment_id <> ''),
    evaluator_version TEXT    NOT NULL,
    decision          TEXT    NOT NULL CHECK (decision IN
                          ('accept', 'reject', 'gather_evidence', 'needs_clarification', 'blocked')),
    accepted_scope    TEXT CHECK (accepted_scope IS NULL OR json_valid(accepted_scope)),
    limitations       TEXT    NOT NULL DEFAULT '[]' CHECK (json_type(limitations) = 'array'),
    next_action       TEXT,
    runner_id         TEXT    NOT NULL,
    tenant_id         TEXT    NOT NULL,
    principal_issuer  TEXT    NOT NULL,
    principal_subject TEXT    NOT NULL,
    issued_at         TEXT    NOT NULL,
    revision          INTEGER NOT NULL DEFAULT 1,
    revises           INTEGER,
    redo_reason       TEXT,
    CONSTRAINT verdicts_identity UNIQUE
        (contract_id, contract_version, artifact_digest, evaluator_version, environment_id,
         revision),
    CONSTRAINT verdicts_tenant_id_key UNIQUE (tenant_id, id),
    CONSTRAINT verdicts_scope_iff_accept CHECK ((decision = 'accept') = (accepted_scope IS NOT NULL)),
    CONSTRAINT verdicts_revision_shape CHECK (
        revision >= 1
        AND (revision = 1) = (revises IS NULL)
        AND (revises IS NULL) = (redo_reason IS NULL)),
    FOREIGN KEY (tenant_id, contract_id) REFERENCES eval_contracts (tenant_id, id),
    FOREIGN KEY (tenant_id, revises) REFERENCES verdicts (tenant_id, id)
);

INSERT INTO verdicts
    (id, contract_id, contract_version, artifact_digest, environment_id, evaluator_version,
     decision, accepted_scope, limitations, next_action, runner_id, tenant_id,
     principal_issuer, principal_subject, issued_at)
SELECT id, contract_id, contract_version, artifact_digest, environment_id, evaluator_version,
       decision, accepted_scope, limitations, next_action, runner_id, tenant_id,
       principal_issuer, principal_subject, issued_at
FROM verdicts_before_0012 ORDER BY id;

DROP TABLE verdicts_before_0012;

CREATE TRIGGER verdicts_no_update BEFORE UPDATE ON verdicts
BEGIN SELECT RAISE(ABORT, 'UPDATE on verdicts is not allowed (insert-only)'); END;
CREATE TRIGGER verdicts_no_delete BEFORE DELETE ON verdicts
BEGIN SELECT RAISE(ABORT, 'DELETE on verdicts is not allowed (insert-only)'); END;
