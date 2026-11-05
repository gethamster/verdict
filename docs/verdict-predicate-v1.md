# Verdict predicate, v1

`oss-verdict run --format in-toto` and `oss-verdict show --format in-toto` print a verdict as an [in-toto Statement v1](https://github.com/in-toto/attestation/blob/main/spec/v1/statement.md). The statement says: these files were judged against this frozen contract, and here is the decision with the evidence it weighed.

```json
{
  "_type": "https://in-toto.io/Statement/v1",
  "subject": [{ "name": "my-project", "digest": { "gitTree": "9f2c…" } }],
  "predicateType": "https://github.com/gethamster/oss-verdict/blob/main/docs/verdict-predicate-v1.md",
  "predicate": { "verdict": {}, "contract": {}, "evidence": [] }
}
```

The statement has the standard fields `_type`, `subject`, `predicateType` and `predicate`. The `predicate` holds three records exactly as the service returned them: the `verdict`, the frozen `contract` it was judged under, and the `evidence` it weighed. Only the `subject` is computed by the CLI, from the files. The verdict's `artifact_digest` must match it, and the CLI refuses to print a statement where it does not.

The statement is unsigned. To sign it, wrap it in a [DSSE envelope](https://github.com/secure-systems-lab/dsse/blob/master/envelope.md) with `payloadType` `application/vnd.in-toto+json`, or in a Sigstore bundle. A consumer should also pin the contract `digest` it expects: the contract's checks are commands chosen by whoever wrote the contract.

## Subject

One entry. `name` is the contract's project. `digest` has one key:

- `gitTree`, in a git work tree: the lowercase hex id of the tree git would write if every change to files git does not ignore were staged, with line endings and the like converted as `.gitattributes` and git config say. That is tracked files, including ones that now match `.gitignore`, plus untracked files that are not ignored, each hashed afresh from disk; files flagged `assume-unchanged` or `skip-worktree` are looked at like any other. Git LFS files count as their pointers, as git stores them. On a clean checkout it equals `git rev-parse HEAD^{tree}`. A nested repository or submodule counts at its checked-out commit; with uncommitted changes inside it, the CLI refuses to judge. Ignored files present before the checks are not covered, and the verdict names them in its `limitations`.
- `ossVerdictManifestSha256`, outside git: the hex part of the verdict's `artifact_digest`, which hashes a manifest of the files (below). It is not the standard `sha256` key, because it is not a hash of one file's bytes.

The CLI holds a `gitTree` to the files on disk twice:

- **Before the checks**, it walks the files and matches them against the tree. Every file and link git does not ignore must be in it with the same kind, executable bit and content, and nothing in the tree may be missing from disk. The CLI hashes the content itself, from one read, as a git blob of the bytes (of a link's target) in the repository's object format. Where that is not the tree's blob, the bytes must be exactly what git's own checkout of the tree's blob writes, with the same attributes and config (`git checkout-index`): converted line endings, an encoding, an expanded `ident`. A file with `filter=lfs` must instead have the tree's blob as its Git LFS pointer (`version https://git-lfs.github.com/spec/v1`, `oid sha256:<SHA-256 of the bytes>`, `size <bytes>`). Any other difference is refused, and nothing is recorded. So one `gitTree` never stands for bytes a checkout of it would not write.
- **After the checks**, it walks the files again and compares each one's kind, executable bit and blob with what it found before, reading the disk, not asking git, since the checks may have changed `.git`. A file changed or deleted, or a new file git does not ignore, is refused, and nothing is recorded. So the subject is the files the checks ran on, unless a check changed a file and put it back before it ended.

### Recompute the subject

Run this from the top of a work tree. It prints the `gitTree` value and leaves the real index and your shell as they were. The private index takes only the list of tracked paths from the real one, so every file is hashed afresh. The settings are the ones the CLI pins: no hook runs (`core.hooksPath`), and no file-system monitor, sparse checkout, replaced object or fetch changes what git reads. The CLI also sets `core.ignoreCase` to match the file system, as `git clone` does. Any git version works; one that does not know a setting ignores it. Hashing a Git LFS file whose content is present needs git-lfs.

```sh
(
  set -e
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  export GIT_NO_REPLACE_OBJECTS=1 GIT_NO_LAZY_FETCH=1
  set -- -c core.safecrlf=false -c core.fsmonitor=false -c core.untrackedCache=false \
    -c core.checkStat=default -c core.trustctime=true -c core.useReplaceRefs=false \
    -c core.sparseCheckout=false -c core.sparseCheckoutCone=false -c index.sparse=false \
    -c protocol.allow=never -c core.hooksPath=/dev/null
  git "$@" ls-files -s -z | GIT_INDEX_FILE="$tmp/index" git "$@" update-index -z --index-info
  GIT_INDEX_FILE="$tmp/index" git "$@" add --all
  GIT_INDEX_FILE="$tmp/index" git "$@" write-tree
)
```

## Artifact digest

The verdict's `artifact_digest` is

```
"sha256:" + hex(SHA-256("oss-verdict.artifact" || 0x00 || JCS(body)))
```

where JCS is [RFC 8785](https://www.rfc-editor.org/rfc/rfc8785) canonical JSON and `body` is one of:

- `{"digest_version": 1, "kind": "git_tree", "object_format": "sha1", "tree": "<gitTree>"}`, where `object_format` is `sha1` or `sha256`, as `git rev-parse --show-object-format` prints it;
- `{"digest_version": 1, "kind": "manifest", "files": [{"path", "mode", "sha256"}, …]}`. This is one entry per file and symlink under the directory, sorted by `path`, skipping anything named `.git` and anything else that is not a file, folder or symlink (a pipe, say); the verdict names the skipped `.git` folders below the top and the other skipped entries in its `limitations`. `path` is relative and `/`-separated (a `\` in a name is kept, except on Windows, where it separates folders). `mode` is `100644`, `100755` (any execute bit) or `120000` (symlink). `sha256` is the hex SHA-256 of the content, or of the symlink's target path. Paths must be UTF-8.

## Predicate

In each list below, a bullet names the record's fields before its colon.

### `verdict`

The stored verdict record:

- `id`: its id in the service that issued it.
- `decision`: `accept`, `reject`, `gather_evidence`, `needs_clarification` or `blocked`.
- `evaluator_version`: the version of the rules that decided.
- `accepted_scope`: set only on accept, with the `artifact_digest`, the `environment_id` it was judged in and the `coverage`.
- `next_action`: what to do next; absent on accept.
- `limitations`: what the verdict does not cover, such as ignored files that were present.
- `issued_at`: when it was issued.
- `contract_id`, `contract_version` and `artifact_digest`: what it binds.
- `environment_id`: the environment it was judged in. A verdict weighs only evidence collected there, and the same files get one verdict per environment.
- `runner_id`: who asked for it; the CLI writes `oss-verdict-cli` and the attempt id.
- `tenant_id`: the organization.
- `principal_issuer` and `principal_subject`: who acted, recorded as given and not verified.
- `obligations`: one row per obligation, each with:
  - `obligation_id`: which obligation.
  - `state`: `supported`, `contradicted`, `unknown` or `inconclusive`.
  - `evidence_ids`: the evidence weighed.
  - `reason`: why, in words.

### `contract`

The frozen contract record:

- `id`: its id in the service.
- `key`: the contract's name, with:
  - `tenant`, `project`, `thread` and `version`: the four parts.
- `checks`: each check, with:
  - `id`, `run` and `timeout_secs`: its name, its `sh -c` command, and its timeout (always present).
  - `expect`: the text a pass needs in the output, when set.
- `obligations`: as frozen, each with:
  - `id`, `claim`, `kind`, `mandatory`, `applicability` and `scope`: what it promises.
  - `evidence_requirement`: what counts, with:
    - `producer` and `required_coverage`: the check that produces its evidence, and how much is enough.
  - `acceptance_rule`, `falsifier`, `limitations` and `origin`: how it is judged and where it came from. `kind` and `origin` are open strings: a known name or one the project defined, so do not check them against a fixed list.
  - `decision_ref`: the decision it enforces, when set.
- `decision_refs`: decisions it cites.
- `content_hashes`: hashes of files it depends on.
- `author_model`: who wrote it.
- `frozen_at`: when it was frozen.
- `digest`: computed as below.

```
"sha256:" + hex(SHA-256("supabuild.eval-contract" || 0x00 || JCS({"digest_version": 1, "contract": input})))
```

`input` is `{tenant, project, thread, version, checks, obligations, decision_refs, content_hashes}`, with `obligations` left out when empty. The domain string is fixed.

### `evidence`

The evidence records the verdict weighed, by id:

- `id`: its id in the service.
- `contract_id`, `obligation_id` and `attempt_id`: what it is evidence for, and the attempt that produced it.
- `artifact_digest`: the files it observed.
- `environment_id`: where it was collected, which is where the verdict was judged.
- `procedure_id`, `procedure_version` and `producer_identity`: what produced it. The CLI writes the check id, `sh-check/1` and `oss-verdict-cli`.
- `tenant_id`, `principal_issuer` and `principal_subject`: the organization, and who acted.
- `observation`: the producer's result. The CLI records:
  - `result`: `pass` or `fail`; a check that could not run is never recorded.
  - `exit_code`: the exit status, null when the shell was killed by a signal.
  - `duration_ms`: how long it took.
  - `note`: why it failed, when the exit status alone does not say.
- `limitations`: what it does not cover.
- `collection_status` and `artifact_match`: whether collection was complete, and whether it observed the exact files.
- `collected_at`: when it was recorded.

Consumers must ignore fields they do not recognize. A change that removes or redefines a field is a new major version with a new `predicateType`.
