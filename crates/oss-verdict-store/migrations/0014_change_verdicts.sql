-- A controller binds a stored verdict to the exact change revision it judged.
CREATE TABLE oss_verdict.change_verdicts (
    id BIGSERIAL PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    repository_id TEXT NOT NULL,
    head_sha TEXT NOT NULL,
    verdict_id BIGINT NOT NULL,
    FOREIGN KEY (tenant_id, verdict_id) REFERENCES oss_verdict.verdicts (tenant_id, id),
    UNIQUE (tenant_id, project_id, thread_id, repository_id, head_sha, verdict_id)
);
CREATE INDEX change_verdicts_lookup ON oss_verdict.change_verdicts (tenant_id, project_id, thread_id, repository_id, head_sha, id);
CREATE TRIGGER change_verdicts_insert_only
    BEFORE UPDATE OR DELETE ON oss_verdict.change_verdicts
    FOR EACH ROW EXECUTE FUNCTION oss_verdict.reject_mutation();
