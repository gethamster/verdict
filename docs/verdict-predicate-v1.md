# Verdict predicate, v1

`oss-verdict run --in-toto` and `oss-verdict verdict show --in-toto` print a verdict as an [in-toto Statement v1](https://github.com/in-toto/attestation/blob/main/spec/v1/statement.md). The statement says: these files were judged against this frozen contract, and here is the decision with the evidence it weighed.

```json
{
  "_type": "https://in-toto.io/Statement/v1",
  "subject": [{ "name": "my-project", "digest": { "gitTree": "9f2c…" } }],
  "predicateType": "https://github.com/gethamster/oss-verdict/blob/main/docs/verdict-predicate-v1.md",
  "predicate": { "verdict": {}, "contract": {}, "evidence": [], "artifact": {} }
}
```

The statement has the standard fields `_type`, `subject`, `predicateType` and `predicate`. The `predicate` has four fields: `verdict`, `contract` and `evidence` are the stored records, unchanged, and `artifact` is the files they are about. Nothing in it comes from the request that printed it.

The statement is unsigned. To sign it, wrap it in a [DSSE envelope](https://github.com/secure-systems-lab/dsse/blob/master/envelope.md) with `payloadType` `application/vnd.in-toto+json`, or in a Sigstore bundle. A consumer should also pin the contract `digest` it expects: the contract's checks are commands chosen by whoever wrote the contract.

## Subject

One entry. `name` is the contract's project. `digest` has one key:

- `gitTree`, in a git work tree: the lowercase hex id of the tree git would write if every change the checks can see were staged. That covers tracked files, including ones that now match `.gitignore`, plus untracked files that are not ignored, and files flagged `assume-unchanged` or `skip-worktree` are looked at like any other. On a clean checkout it equals `git rev-parse HEAD^{tree}`. Submodules count at their checked-out commit.
- `ossVerdictManifestSha256`, outside git: the hex part of the artifact digest of a manifest (below). It is not the standard `sha256` key, because it is not a hash of one file's bytes.

### Recompute the subject

Run this from the top of the work tree. It prints the `gitTree` value and leaves the real index alone (git 2.31 or later):

```sh
real="$(git rev-parse --path-format=absolute --git-path index)"
tmp="$(mktemp)"
if [ -f "$real" ]; then cp "$real" "$tmp"; else rm -f "$tmp"; fi
export GIT_INDEX_FILE="$tmp"
set -- -c core.autocrlf=false -c core.safecrlf=false -c core.fsmonitor=false -c core.untrackedCache=false
git "$@" ls-files -z | git "$@" update-index --no-assume-unchanged -z --stdin
git "$@" ls-files -z | git "$@" update-index --no-skip-worktree -z --stdin
git "$@" add --all
git "$@" write-tree
rm -f "$tmp"
```

## Artifact

`predicate.artifact` is `{"digest", "kind"}`. `kind` is `git_tree` or `manifest`. `digest` is

```
"sha256:" + hex(SHA-256("oss-verdict.artifact" || 0x00 || JCS(body)))
```

where JCS is [RFC 8785](https://www.rfc-editor.org/rfc/rfc8785) canonical JSON and `body` is one of:

- `{"digest_version": 1, "kind": "git_tree", "object_format": "sha1", "tree": "<gitTree>"}`, where `object_format` is `sha1` or `sha256`, as `git rev-parse --show-object-format` prints it;
- `{"digest_version": 1, "kind": "manifest", "files": [{"path", "mode", "sha256"}, …]}`. This is one entry per file under the directory, sorted by `path`, skipping anything named `.git`. `path` is relative and `/`-separated. `mode` is `100644`, `100755` (any execute bit) or `120000` (symlink). `sha256` is the hex SHA-256 of the content, or of the symlink's target path. Paths must be UTF-8, and other file types are refused.

## Predicate

### `verdict`

The stored verdict record:

- `id`.
- `decision`: `accept`, `reject`, `gather_evidence`, `needs_clarification` or `blocked`.
- `evaluator_version`: the version of the rules that decided.
- `accepted_scope`: set only on accept. It holds the `artifact_digest`, the `environment_id` it was judged in and the `coverage`.
- `next_action`: absent on accept.
- `limitations`.
- `issued_at`.
- What it binds: `contract_id`, `contract_version` and `artifact_digest`.
- `runner_id`: who asked for it.
- `tenant_id`: the organization.
- `principal_issuer` and `principal_subject`: recorded as given, not verified.
- `obligations`: one row per obligation. Each row has its `obligation_id`, a `state` (`supported`, `contradicted`, `unknown` or `inconclusive`), the `evidence_ids` weighed and a `reason`.

### `contract`

The frozen contract record:

- `id`.
- `key`: `tenant`, `project`, `thread` and `version`.
- `checks`: each check's `id`, `run` command, and `expect` and `timeout_secs` when set.
- `obligations`: as frozen. Each one has:
  - `id`, `claim`, `kind`, `mandatory`, `applicability` and `scope`;
  - `evidence_requirement`: its `producer` (the check id), `required_coverage` and `min_confidence`;
  - `acceptance_rule`, `falsifier`, `limitations` and `origin`.
- `decision_refs`.
- `content_hashes`.
- `author_model`: who wrote it.
- `frozen_at`.
- `digest`:
  ```
  "sha256:" + hex(SHA-256("supabuild.eval-contract" || 0x00 || JCS({"digest_version": 1, "contract": input})))
  ```
  `input` is `{tenant, project, thread, version, checks, obligations, decision_refs, content_hashes}`, with `obligations` left out when empty. The domain string is historical and fixed.

### `evidence`

The evidence records the verdict weighed, by id:

- `id`.
- `contract_id`, `obligation_id` and `attempt_id`.
- `artifact_digest`, plus `artifact_kind` and `artifact_ref` when given.
- `environment_id`: where it was collected, which is where the verdict was judged.
- `procedure_id`, `procedure_version` and `producer_identity`.
- `tenant_id`, `principal_issuer` and `principal_subject`.
- `check_run_id`.
- `observation`. Its shape is the producer's. The CLI records:
  - `result`: `pass` or `fail`. A check that could not run is never recorded.
  - `exit_code`: null when the shell was killed by a signal.
  - `duration_ms`.
  - `note`, when the exit status alone does not explain a fail.
- `limitations`.
- `collection_status` and `artifact_match`.
- `collected_at`.

Consumers must ignore fields they do not recognize. A change that removes or redefines a field is a new major version with a new `predicateType`.
