-- Idempotency-Key ledger. Stores a request hash and the final status only;
-- response bodies are never stored.
CREATE TABLE oss_verdict.idempotency_keys (
    scope        TEXT        NOT NULL, -- e.g. "POST /v1/contracts" + tenant
    key          TEXT        NOT NULL,
    request_hash TEXT        NOT NULL,
    status_code  SMALLINT,             -- NULL while in progress
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at TIMESTAMPTZ,
    PRIMARY KEY (scope, key)
);
