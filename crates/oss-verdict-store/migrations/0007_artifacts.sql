-- M3: Artifact (harness §8.2) — the exact deliverable or external state under
-- evaluation, keyed by a caller-supplied opaque `artifact_digest` (e.g. a git
-- tree/commit sha). The service stores it verbatim and does NOT recompute it
-- (OQ-6); it is the join key for evidence freshness. Insert-only.
--
-- The digest is scoped to the organization: the PRIMARY KEY is
-- (tenant_id, artifact_digest), so the same digest registered by two
-- organizations stays two separate rows, and evidence binds an artifact by this
-- composite key so one organization's evidence can never attach to another's.
CREATE TABLE oss_verdict.artifacts (
    artifact_digest       TEXT        NOT NULL,            -- opaque sha256:, stored verbatim
    kind                  TEXT        NOT NULL,
    ref                   TEXT,
    thread_id             TEXT        NOT NULL,
    tenant_id             TEXT        NOT NULL,            -- organization (tenant key)
    principal_issuer      TEXT        NOT NULL,            -- stored verbatim, unverified
    principal_subject     TEXT        NOT NULL,            -- stored verbatim, unverified
    recorded_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, artifact_digest)
);

CREATE TRIGGER artifacts_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.artifacts
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
