//! A verdict as an [in-toto Statement v1](https://github.com/in-toto/attestation/blob/main/spec/v1/statement.md):
//! the artifact is the subject and the verdict is the predicate. The statement
//! is unsigned; it is the payload a DSSE envelope or Sigstore bundle signs
//! (`payloadType` `application/vnd.in-toto+json`).
//!
//! The predicate is documented in `docs/verdict-predicate-v1.md`.

use crate::contract::ContractFile;
use crate::flow::Report;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

pub const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";

/// Names this predicate and its major version, and resolves to its
/// documentation.
pub const PREDICATE_TYPE: &str =
    "https://github.com/gethamster/oss-verdict/blob/main/docs/verdict-predicate-v1.md";

/// DigestSet key for an artifact that is not a git tree: the lowercase hex
/// SHA-256 of oss-verdict's canonical file manifest. Not the standard
/// `sha256` key, because it is not a hash of the artifact's bytes.
pub const MANIFEST_DIGEST_KEY: &str = "ossVerdictManifestSha256";

pub fn statement(c: &ContractFile, r: &Report) -> Value {
    json!({
        "_type": STATEMENT_TYPE,
        "subject": [{ "name": c.project, "digest": subject_digest(r) }],
        "predicateType": PREDICATE_TYPE,
        "predicate": predicate(c, r),
    })
}

fn subject_digest(r: &Report) -> Value {
    let mut d = Map::new();
    match &r.artifact.git_tree {
        // The standard DigestSet key: anyone with git can recompute it.
        Some(tree) => d.insert("gitTree".into(), tree.as_str().into()),
        None => d.insert(
            MANIFEST_DIGEST_KEY.into(),
            r.artifact
                .digest
                .trim_start_matches("sha256:")
                .to_owned()
                .into(),
        ),
    };
    Value::Object(d)
}

fn predicate(c: &ContractFile, r: &Report) -> Value {
    let weighed: BTreeSet<i64> = r.verdict["obligations"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|o| o["evidence_ids"].as_array().into_iter().flatten())
        .filter_map(Value::as_i64)
        .collect();
    let evidence: Vec<Value> = r
        .evidence
        .iter()
        .filter(|e| e["id"].as_i64().is_some_and(|id| weighed.contains(&id)))
        .map(|e| {
            json!({
                "id": e["id"], "obligation_id": e["obligation_id"],
                "procedure_id": e["procedure_id"], "procedure_version": e["procedure_version"],
                "producer_identity": e["producer_identity"], "observation": e["observation"],
                "artifact_digest": e["artifact_digest"], "environment_id": e["environment_id"],
                "collected_at": e["collected_at"],
            })
        })
        .collect();
    json!({
        "verdict": r.verdict,
        "contract": {
            "tenant": c.tenant, "project": c.project, "thread": c.thread,
            "version": c.version, "digest": r.contract["digest"],
        },
        "artifact": { "digest": r.artifact.digest, "kind": r.artifact.kind },
        "environment": r.env,
        "evidence": evidence,
    })
}
