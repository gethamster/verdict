-- M3: the typed Obligation layer is frozen with the contract. eval_contracts is
-- already insert-only, so obligations cannot be edited after freeze. Additive
-- and defaulted so existing rows and the dedup/freeze paths are unaffected.
ALTER TABLE oss_verdict.eval_contracts
    ADD COLUMN obligations JSONB NOT NULL DEFAULT '[]'::jsonb;

-- Tenant-scoped unique key so M3 rows can reference a contract within its
-- organization (the tenant key is the organization). The surrogate id stays the
-- PRIMARY KEY; this adds the (tenant_id, id) uniqueness that attempts, evidence
-- and verdicts point at via composite FKs, so a row in one organization can
-- never attach to another organization's contract. New statement on a migration
-- that is unmerged in this series; 0001-0004 are untouched.
ALTER TABLE oss_verdict.eval_contracts
    ADD CONSTRAINT eval_contracts_tenant_id_key UNIQUE (tenant_id, id);
