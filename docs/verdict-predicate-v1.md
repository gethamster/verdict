# Verdict predicate, v1

`oss-verdict run --in-toto` and `oss-verdict verdict show --in-toto` print a verdict as an [in-toto Statement v1](https://github.com/in-toto/attestation/blob/main/spec/v1/statement.md). The statement says: this artifact was judged against this frozen contract, in this environment, by this evaluator, and here is the decision with the evidence it weighed.

```json
{
  "_type": "https://in-toto.io/Statement/v1",
  "subject": [{ "name": "my-project", "digest": { "gitTree": "9f2c…" } }],
  "predicateType": "https://github.com/gethamster/oss-verdict/blob/main/docs/verdict-predicate-v1.md",
  "predicate": { "verdict": {}, "contract": {}, "artifact": {}, "environment": "…", "evidence": [] }
}
```

The statement is unsigned. To sign it, wrap it in a [DSSE envelope](https://github.com/secure-systems-lab/dsse/blob/master/envelope.md) with `payloadType` `application/vnd.in-toto+json`, or in a Sigstore bundle.

## Subject

One entry. `name` is the contract's project. `digest` identifies the files that were judged:

- `gitTree`: in a git work tree, the lowercase hex id of the tree git would write for the working tree (untracked files included, ignored files excluded). This is the standard in-toto DigestSet key, so anyone can recompute it with `git add -A && git write-tree` against a temporary index.
- `ossVerdictManifestSha256`: outside git, the lowercase hex SHA-256 of oss-verdict's canonical file manifest: `"oss-verdict.artifact"`, a zero byte, then the RFC 8785 JSON of `{"digest_version": 1, "kind": "manifest", "files": [{"path", "mode", "sha256"}, …]}` with files sorted by path. It is not the standard `sha256` key, because it is not a hash of one file's bytes.

## Predicate

| Field | Meaning |
|---|---|
| `verdict` | The stored verdict record, unchanged: `id`; `decision` (`accept`, `reject`, `gather_evidence`, `needs_clarification` or `blocked`); `evaluator_version`; `accepted_scope`, set only on accept; `next_action`; `limitations`; `issued_at`; the `contract_id`, `contract_version` and `artifact_digest` it binds; the `runner_id` that issued it; the organization as `tenant_id`; the acting principal as `principal_issuer` and `principal_subject` (recorded as given, not verified); and `obligations`, one entry per obligation with its `obligation_id`, `state` (`supported`, `contradicted`, `unknown` or `inconclusive`), the `evidence_ids` weighed and a `reason`. |
| `contract` | The frozen contract judged against: `tenant`, `project`, `thread`, `version` and its `digest` (`sha256:` over the contract's canonical JSON). |
| `artifact` | oss-verdict's own artifact `digest` (`sha256:` over canonical JSON of the git tree or the manifest) and its `kind`, `git_tree` or `manifest`. |
| `environment` | The environment id the evidence and the verdict are bound to. |
| `evidence` | Each piece of evidence the verdict weighed: `id`, `obligation_id`, `procedure_id`, `procedure_version`, `producer_identity`, `observation` (`result` `pass`, `fail`, `error` or `skip`, with `exit_code`, `duration_ms` and an optional `note`), `artifact_digest`, `environment_id` and `collected_at`. |

Consumers must ignore fields they do not recognize. A change that removes or redefines a field is a new major version with a new `predicateType`.
