CREATE TABLE change_verdicts (
    id INTEGER PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    repository_id TEXT NOT NULL,
    head_sha TEXT NOT NULL,
    verdict_id INTEGER NOT NULL,
    FOREIGN KEY (tenant_id, verdict_id) REFERENCES verdicts (tenant_id, id),
    UNIQUE (tenant_id, project_id, thread_id, repository_id, head_sha, verdict_id)
);
CREATE INDEX change_verdicts_lookup ON change_verdicts (tenant_id, project_id, thread_id, repository_id, head_sha, id);
CREATE TRIGGER change_verdicts_no_update BEFORE UPDATE ON change_verdicts
BEGIN SELECT RAISE(ABORT, 'UPDATE on change_verdicts is not allowed (insert-only)'); END;
CREATE TRIGGER change_verdicts_no_delete BEFORE DELETE ON change_verdicts
BEGIN SELECT RAISE(ABORT, 'DELETE on change_verdicts is not allowed (insert-only)'); END;
