-- M3: Evidence (harness §8.2) — an Observation linked to an obligation with
-- provenance, freshness and limitations. When the producer is a Check,
-- check_run_id references the raw check_runs Observation; `observation` carries
-- the structured result for non-check producers (measurement, comparison,
-- invariant, review). There is deliberately NO decision column: the producer
-- records observations, it cannot write the acceptance record (role separation,
-- harness §9.3). Insert-only.
-- Evidence is tenant-scoped: the contract, attempt and artifact it references
-- must all belong to the same organization. The foreign keys are therefore
-- composite on (tenant_id, ...), so evidence recorded for one organization can
-- never bind a contract, attempt or artifact owned by another. The `check_run_id`
-- link to the raw Observation stays a plain FK (check_runs predates tenant
-- scoping and is unchanged here).
ALTER TABLE oss_verdict.check_runs
    ADD CONSTRAINT check_runs_contract_key UNIQUE (id, contract_id);

CREATE TABLE oss_verdict.evidence (
    id                    BIGSERIAL   PRIMARY KEY,
    contract_id           BIGINT      NOT NULL,
    obligation_id         TEXT        NOT NULL,
    attempt_id            TEXT        NOT NULL,
    artifact_digest       TEXT        NOT NULL,
    environment_id        TEXT,
    procedure_id          TEXT,
    procedure_version     TEXT,
    producer_identity     TEXT,
    tenant_id             TEXT        NOT NULL,            -- organization (tenant key)
    principal_issuer      TEXT        NOT NULL,            -- stored verbatim, unverified
    principal_subject     TEXT        NOT NULL,            -- stored verbatim, unverified
    check_run_id          BIGINT,
    observation           JSONB       NOT NULL DEFAULT '{}'::jsonb,
    limitations           TEXT[]      NOT NULL DEFAULT '{}',
    collection_status     TEXT        NOT NULL CHECK (collection_status IN ('complete', 'partial')),
    artifact_match        BOOLEAN     NOT NULL,
    collected_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- The verdict rules read observation.result and observation.confidence.
    CONSTRAINT evidence_observation_result CHECK (
        COALESCE(observation->>'result', '') IN ('pass', 'fail', 'error', 'skip')),
    CONSTRAINT evidence_observation_confidence CHECK (
        NOT (observation ? 'confidence')
        OR (jsonb_typeof(observation->'confidence') = 'number'
            AND (observation->>'confidence')::double precision BETWEEN 0 AND 1)),
    FOREIGN KEY (tenant_id, contract_id)
        REFERENCES oss_verdict.eval_contracts (tenant_id, id),
    FOREIGN KEY (tenant_id, attempt_id, contract_id)
        REFERENCES oss_verdict.attempts (tenant_id, id, contract_id),
    -- A check run belongs to a contract, and the contract to an organization, so
    -- binding the run through (id, contract_id) keeps it in the same organization.
    FOREIGN KEY (check_run_id, contract_id)
        REFERENCES oss_verdict.check_runs (id, contract_id),
    FOREIGN KEY (tenant_id, artifact_digest)
        REFERENCES oss_verdict.artifacts (tenant_id, artifact_digest)
);

CREATE INDEX evidence_lookup_idx
    ON oss_verdict.evidence (contract_id, obligation_id, artifact_digest);

CREATE TRIGGER evidence_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.evidence
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
