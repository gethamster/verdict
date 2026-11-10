# Verdict predicate, v1

`oss-verdict run --format in-toto` and `oss-verdict show --format in-toto` print a verdict as an [in-toto Statement v1](https://github.com/in-toto/attestation/blob/main/spec/v1/statement.md). The statement says: these files were judged against this frozen contract, and here is the decision with the evidence it weighed.

```json
{
  "_type": "https://in-toto.io/Statement/v1",
  "subject": [{ "name": "my-project", "digest": { "ossVerdictManifestSha256": "9f2c…" } }],
  "predicateType": "https://github.com/gethamster/oss-verdict/blob/main/docs/verdict-predicate-v1.md",
  "predicate": { "verdict": {}, "contract": {}, "evidence": [], "commit": "4e1a…" }
}
```

The statement has the standard fields `_type`, `subject`, `predicateType` and `predicate`. The `predicate` holds three records exactly as the service returned them: the `verdict`, the frozen `contract` it was judged under, and the `evidence` it weighed. Only the `subject` is computed by the CLI, from the files. The verdict's `artifact_digest` must match it, and the CLI refuses to print a statement where it does not. `commit`, when there is one, is informational: the commit checked out where the files were read (or the one `show --commit` exported); the files may differ from it, and only the subject identifies them.

The statement is unsigned. To sign it, wrap it in a [DSSE envelope](https://github.com/secure-systems-lab/dsse/blob/master/envelope.md) with `payloadType` `application/vnd.in-toto+json`, or in a Sigstore bundle. A consumer should also pin the contract `digest` it expects: the contract's checks are commands chosen by whoever wrote the contract.

## Subject

One entry. `name` is the contract's project. `digest` has one key, `ossVerdictManifestSha256`: the hex part of the verdict's `artifact_digest`, which hashes a manifest of the files exactly as they were on disk (below). It is not the standard `sha256` key, because it is not a hash of one file's bytes.

The files are everything under the judged root: the top of the git work tree holding the project, else the project directory. Every regular file and symlink and every empty folder is an entry; nothing git converts, filters or caches plays a part. Left out are each repository's own `.git`, untracked files git ignores (asked of the judged repository and of each one nested in it; where git has no index, the files a [tracked list](cli.md#trees-without-a-git-index) names are not left out), and pipes, sockets and devices; a name that is not UTF-8 and not ignored is refused. The verdict's `limitations` name all of these but the `.git` folders, and also empty folders git doesn't track and submodules not checked out. A verdict from a fresh CI clone has none, unless the commit has submodules or CI checks out Git LFS pointers. After the checks the CLI reads the files again and compares them with what it hashed, so the subject is the files the checks ran on, unless a check changed a file and put it back before it ended.

`oss-verdict show --commit REV` takes the same digest of a commit: it checks REV out into a private temporary folder as `git clone` on that machine would write it (the machine's global and system git config and the commit's own attributes, never the repository's own config), and digests that. So a gate finds CI's verdict for a commit when both check out files the same way: the same OS family and line-ending settings, and, in a repository with Git LFS files, the same smudging.

### Recompute the subject

On a fresh clone (no ignored files, so nothing to leave out but `.git`), from the top of the work tree, this prints the subject's hex value. It needs Python 3, not git:

```python
import hashlib, json, os, stat

entries = []

def walk(rel):
    names = os.listdir(rel or ".")
    if rel and not names:
        entries.append({"path": rel, "mode": "040000"})
    for name in names:
        if name == ".git":
            continue
        path = f"{rel}/{name}" if rel else name
        st = os.lstat(path)
        if stat.S_ISLNK(st.st_mode):
            target = os.readlink(path).replace(os.sep, "/")
            digest = hashlib.sha256(os.fsencode(target)).hexdigest()
            entries.append({"path": path, "mode": "120000", "sha256": digest})
        elif stat.S_ISDIR(st.st_mode):
            walk(path)
        elif stat.S_ISREG(st.st_mode):
            run = os.name != "nt" and st.st_mode & 0o100
            with open(path, "rb") as f:
                digest = hashlib.sha256(f.read()).hexdigest()
            entries.append({"path": path, "mode": "100755" if run else "100644", "sha256": digest})

walk("")
entries.sort(key=lambda e: e["path"].encode())
body = {"digest_version": 2, "kind": "manifest", "entries": entries}
canon = json.dumps(body, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
print(hashlib.sha256(b"oss-verdict.artifact\0" + canon.encode()).hexdigest())
```

## Artifact digest

The verdict's `artifact_digest` is

```
"sha256:" + hex(SHA-256("oss-verdict.artifact" || 0x00 || JCS(body)))
```

where JCS is [RFC 8785](https://www.rfc-editor.org/rfc/rfc8785) canonical JSON and `body` is `{"digest_version": 2, "kind": "manifest", "entries": [{"path", "mode", "sha256"}, …]}`: one entry per file, symlink and empty folder, sorted by the bytes of `path`. `path` is relative to the judged root, `/`-separated, as the name is on disk (a `\` in a name is kept, except on Windows, where it separates folders), and UTF-8 (files with a name that is not, unless it is ignored, are not judged). `mode` is `100644`, `100755` (the owner may execute it; Windows files never are), `120000` (symlink) or `040000` (empty folder). `sha256` is the hex SHA-256 of the bytes, or of a symlink's target path; an empty folder has none.

Older verdicts have `digest_version` 1. In a git work tree its body was `{"digest_version": 1, "kind": "git_tree", "object_format": "sha1", "tree": "<id>"}`, the id of the tree git would write if every change were staged (line endings converted as the repository said), and the statement's subject key was `gitTree`. Outside git it was `{"digest_version": 1, "kind": "manifest", "files": [{"path", "mode", "sha256"}, …]}`. A version 1 digest never equals a version 2 one, so files judged under it are judged again.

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
- `revision`: 1 for the first verdict for these files in this environment, and one more each time it was [redone](how-it-works.md#revisions). The newest revision is the one that counts. A verdict from a service that predates revisions has none of these three fields and is revision 1.
- `revises`: the `id` of the verdict this one replaced; `null` for revision 1.
- `redo_reason`: why it was redone; `null` for revision 1.
- `contract_id`, `contract_version` and `artifact_digest`: what it binds.
- `environment_id`: the environment it was judged in. A verdict weighs only evidence collected there, and the same files get one verdict per environment.
- `runner_id`: who asked for it; the CLI writes `oss-verdict-cli` and the attempt id.
- `tenant_id`: the organization.
- `principal_issuer` and `principal_subject`: who acted. On a service with credentials, `oss-verdict` and the caller whose token issued it; otherwise recorded as given and not verified.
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
  - `parallel`: `true` on every check when the contract file says `parallel = true`, so `run` may run them at once; absent otherwise.
  - `files`: the files the check lists, each as `{"path", "sha256"}` (the path from the project directory, and the SHA-256 of the file's bytes when the contract was frozen, in hex), in the order listed; absent when it lists none.
  - `inputs`: what the check's result depends on, by the contract author's word, as paths from the project directory, in the order listed; absent when it declares none.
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
  - `output_tail`: for a check that failed and printed something, the last lines it printed, as one text: at most 50 lines and 16 KiB ([how they are kept](cli.md#checks)). A check that prints a secret puts it here.
  - `jobs`: how many checks the run allowed at once.
  - `inputs_digest`: for a check that declares `inputs`, the digest of the files they name (below).
  - `reused_from`: present when the check was not run for these files, because its inputs were unchanged since it passed. It is the id of the evidence of the run that ran the check; the rest of the observation is that evidence's, so `duration_ms` and `jobs` are from that run.
- `limitations`: what it does not cover.
- `collection_status` and `artifact_match`: whether collection was complete, and whether it observed the exact files.
- `collected_at`: when it was recorded.

An `inputs_digest` is `"sha256:" + hex(SHA-256("oss-verdict.inputs" + 0x00 + JCS(body)))`, where `body` is `{"digest_version": 1, "kind": "inputs", "entries": [{"path", "mode", "sha256"}, …]}`: the entries of the artifact's manifest ([above](#artifact-digest)) that are one of the check's inputs or under one, in the manifest's order, each with its `path` from the project directory instead of the judged root. An input is a path from the project directory; it covers the entry of that path and every entry under a folder of that path.

Consumers must ignore fields they do not recognize. A change that removes or redefines a field is a new major version with a new `predicateType`.
