-- oss-verdict's tables for SQLite: the same records, keys and rules as the
-- Postgres migrations 0001-0010, in one file numbered 0010 so both backends
-- report the same schema version. Every later change is a new file with the
-- same number here and in ../migrations.
--
-- SQLite has no JSON or array types: JSON values are TEXT checked with
-- json_valid, and lists are JSON arrays. Timestamps are RFC 3339 TEXT written
-- by the store. Foreign keys are enforced per connection (the store turns them
-- on). Records are insert-only, enforced by triggers, except idempotency keys.

CREATE TABLE eval_contracts (
    id             INTEGER PRIMARY KEY,
    tenant_id      TEXT    NOT NULL,
    project_id     TEXT    NOT NULL,
    thread_id      TEXT    NOT NULL,
    version        INTEGER NOT NULL CHECK (version > 0),
    digest         TEXT    NOT NULL,
    author_model   TEXT    NOT NULL,
    checks         TEXT    NOT NULL CHECK (json_valid(checks)),
    obligations    TEXT    NOT NULL DEFAULT '[]' CHECK (json_type(obligations) = 'array'),
    decision_refs  TEXT    NOT NULL DEFAULT '[]' CHECK (json_type(decision_refs) = 'array'),
    content_hashes TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(content_hashes)),
    frozen_at      TEXT    NOT NULL,
    CONSTRAINT eval_contracts_identity UNIQUE (tenant_id, project_id, thread_id, version),
    CONSTRAINT eval_contracts_tenant_id_key UNIQUE (tenant_id, id)
);

CREATE TABLE check_runs (
    id           INTEGER PRIMARY KEY,
    contract_id  INTEGER NOT NULL REFERENCES eval_contracts (id),
    head_commit  TEXT    NOT NULL,
    check_id     TEXT    NOT NULL,
    verdict      TEXT    NOT NULL CHECK (verdict IN ('pass', 'fail', 'error', 'skip')),
    confidence   REAL,
    evidence_ref TEXT,
    runner_id    TEXT    NOT NULL,
    at           TEXT    NOT NULL,
    CONSTRAINT check_runs_contract_key UNIQUE (id, contract_id)
);

CREATE TABLE idempotency_keys (
    scope        TEXT    NOT NULL,
    key          TEXT    NOT NULL,
    request_hash TEXT    NOT NULL,
    status_code  INTEGER,             -- NULL while in progress
    created_at   INTEGER NOT NULL,    -- unix seconds, for the in-progress lease
    completed_at INTEGER,
    PRIMARY KEY (scope, key)
);

CREATE TABLE attempts (
    id                    TEXT    NOT NULL,
    thread_id             TEXT    NOT NULL,
    contract_id           INTEGER NOT NULL,
    tenant_id             TEXT    NOT NULL,
    project_id            TEXT    NOT NULL,
    principal_issuer      TEXT    NOT NULL,
    principal_subject     TEXT    NOT NULL,
    model_provider        TEXT,
    model_version         TEXT,
    generation_settings   TEXT CHECK (generation_settings IS NULL OR json_valid(generation_settings)),
    toolset_version       TEXT,
    shim_policy_version   TEXT,
    active_shims          TEXT    NOT NULL DEFAULT '[]' CHECK (json_type(active_shims) = 'array'),
    environment_id        TEXT,
    input_artifact_digest TEXT,
    budget                TEXT CHECK (budget IS NULL OR json_valid(budget)),
    started_at            TEXT    NOT NULL,
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT attempts_contract_key UNIQUE (tenant_id, id, contract_id),
    FOREIGN KEY (tenant_id, contract_id) REFERENCES eval_contracts (tenant_id, id)
);

CREATE TABLE artifacts (
    artifact_digest   TEXT NOT NULL,
    kind              TEXT NOT NULL,
    ref               TEXT,
    thread_id         TEXT NOT NULL,
    tenant_id         TEXT NOT NULL,
    principal_issuer  TEXT NOT NULL,
    principal_subject TEXT NOT NULL,
    recorded_at       TEXT NOT NULL,
    PRIMARY KEY (tenant_id, artifact_digest)
);

CREATE TABLE evidence (
    id                INTEGER PRIMARY KEY,
    contract_id       INTEGER NOT NULL,
    obligation_id     TEXT    NOT NULL,
    attempt_id        TEXT    NOT NULL,
    artifact_digest   TEXT    NOT NULL,
    environment_id    TEXT,
    procedure_id      TEXT,
    procedure_version TEXT,
    producer_identity TEXT,
    tenant_id         TEXT    NOT NULL,
    principal_issuer  TEXT    NOT NULL,
    principal_subject TEXT    NOT NULL,
    check_run_id      INTEGER,
    observation       TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(observation)),
    limitations       TEXT    NOT NULL DEFAULT '[]' CHECK (json_type(limitations) = 'array'),
    collection_status TEXT    NOT NULL CHECK (collection_status IN ('complete', 'partial')),
    artifact_match    INTEGER NOT NULL CHECK (artifact_match IN (0, 1)),
    collected_at      TEXT    NOT NULL,
    CONSTRAINT evidence_observation_result CHECK (
        coalesce(json_extract(observation, '$.result'), '') IN ('pass', 'fail', 'error', 'skip')
        AND json_type(observation, '$.result') = 'text'),
    CONSTRAINT evidence_observation_confidence CHECK (
        json_type(observation, '$.confidence') IS NULL
        OR (json_type(observation, '$.confidence') IN ('integer', 'real')
            AND json_extract(observation, '$.confidence') BETWEEN 0 AND 1)),
    FOREIGN KEY (tenant_id, contract_id) REFERENCES eval_contracts (tenant_id, id),
    FOREIGN KEY (tenant_id, attempt_id, contract_id)
        REFERENCES attempts (tenant_id, id, contract_id),
    FOREIGN KEY (check_run_id, contract_id) REFERENCES check_runs (id, contract_id),
    FOREIGN KEY (tenant_id, artifact_digest) REFERENCES artifacts (tenant_id, artifact_digest)
);

CREATE INDEX evidence_lookup_idx ON evidence (contract_id, obligation_id, artifact_digest);

-- A verdict judges one artifact in one environment.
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
    CONSTRAINT verdicts_identity UNIQUE
        (contract_id, contract_version, artifact_digest, evaluator_version, environment_id),
    CONSTRAINT verdicts_tenant_id_key UNIQUE (tenant_id, id),
    CONSTRAINT verdicts_scope_iff_accept CHECK ((decision = 'accept') = (accepted_scope IS NOT NULL)),
    FOREIGN KEY (tenant_id, contract_id) REFERENCES eval_contracts (tenant_id, id)
);

CREATE TABLE verdict_obligations (
    id            INTEGER PRIMARY KEY,
    verdict_id    INTEGER NOT NULL,
    tenant_id     TEXT    NOT NULL,
    obligation_id TEXT    NOT NULL,
    state         TEXT    NOT NULL CHECK (state IN
                      ('supported', 'contradicted', 'unknown', 'inconclusive')),
    evidence_ids  TEXT    NOT NULL DEFAULT '[]' CHECK (json_type(evidence_ids) = 'array'),
    reason        TEXT,
    FOREIGN KEY (tenant_id, verdict_id) REFERENCES verdicts (tenant_id, id)
);

CREATE INDEX verdict_obligations_verdict_idx ON verdict_obligations (verdict_id);

-- Insert-only records: no UPDATE or DELETE, ever.
CREATE TRIGGER eval_contracts_no_update BEFORE UPDATE ON eval_contracts
BEGIN SELECT RAISE(ABORT, 'UPDATE on eval_contracts is not allowed (insert-only)'); END;
CREATE TRIGGER eval_contracts_no_delete BEFORE DELETE ON eval_contracts
BEGIN SELECT RAISE(ABORT, 'DELETE on eval_contracts is not allowed (insert-only)'); END;
CREATE TRIGGER check_runs_no_update BEFORE UPDATE ON check_runs
BEGIN SELECT RAISE(ABORT, 'UPDATE on check_runs is not allowed (insert-only)'); END;
CREATE TRIGGER check_runs_no_delete BEFORE DELETE ON check_runs
BEGIN SELECT RAISE(ABORT, 'DELETE on check_runs is not allowed (insert-only)'); END;
CREATE TRIGGER attempts_no_update BEFORE UPDATE ON attempts
BEGIN SELECT RAISE(ABORT, 'UPDATE on attempts is not allowed (insert-only)'); END;
CREATE TRIGGER attempts_no_delete BEFORE DELETE ON attempts
BEGIN SELECT RAISE(ABORT, 'DELETE on attempts is not allowed (insert-only)'); END;
CREATE TRIGGER artifacts_no_update BEFORE UPDATE ON artifacts
BEGIN SELECT RAISE(ABORT, 'UPDATE on artifacts is not allowed (insert-only)'); END;
CREATE TRIGGER artifacts_no_delete BEFORE DELETE ON artifacts
BEGIN SELECT RAISE(ABORT, 'DELETE on artifacts is not allowed (insert-only)'); END;
CREATE TRIGGER evidence_no_update BEFORE UPDATE ON evidence
BEGIN SELECT RAISE(ABORT, 'UPDATE on evidence is not allowed (insert-only)'); END;
CREATE TRIGGER evidence_no_delete BEFORE DELETE ON evidence
BEGIN SELECT RAISE(ABORT, 'DELETE on evidence is not allowed (insert-only)'); END;
CREATE TRIGGER verdicts_no_update BEFORE UPDATE ON verdicts
BEGIN SELECT RAISE(ABORT, 'UPDATE on verdicts is not allowed (insert-only)'); END;
CREATE TRIGGER verdicts_no_delete BEFORE DELETE ON verdicts
BEGIN SELECT RAISE(ABORT, 'DELETE on verdicts is not allowed (insert-only)'); END;
CREATE TRIGGER verdict_obligations_no_update BEFORE UPDATE ON verdict_obligations
BEGIN SELECT RAISE(ABORT, 'UPDATE on verdict_obligations is not allowed (insert-only)'); END;
CREATE TRIGGER verdict_obligations_no_delete BEFORE DELETE ON verdict_obligations
BEGIN SELECT RAISE(ABORT, 'DELETE on verdict_obligations is not allowed (insert-only)'); END;
