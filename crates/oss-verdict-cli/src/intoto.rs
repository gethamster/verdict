//! A verdict as an [in-toto Statement v1](https://github.com/in-toto/attestation/blob/main/spec/v1/statement.md):
//! the artifact is the subject and the verdict is the predicate. The statement
//! is unsigned; it is the payload a DSSE envelope or Sigstore bundle signs
//! (`payloadType` `application/vnd.in-toto+json`).
//!
//! The predicate is the service's records exactly as it returned them: the
//! verdict, the frozen contract it was judged under and the evidence it
//! weighed. Only the subject is computed here, from the files, and the
//! verdict's `artifact_digest` binds it. Documented in
//! `docs/verdict-predicate-v1.md`.

use crate::artifact::Kind;
use crate::flow::Report;
use serde_json::{json, Value};

pub const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";

/// Names this predicate and its major version, and resolves to its
/// documentation.
pub const PREDICATE_TYPE: &str =
    "https://github.com/gethamster/oss-verdict/blob/main/docs/verdict-predicate-v1.md"; // rename:keep

/// DigestSet key for an artifact that is not a git tree: the hex part of the
/// artifact digest of its file manifest. Not the standard `sha256` key,
/// because it is not a hash of the artifact's bytes.
pub const MANIFEST_DIGEST_KEY: &str = "ossVerdictManifestSha256"; // rename:keep

pub fn statement(r: &Report) -> Value {
    let digest = match r.artifact.kind() {
        // The standard DigestSet key: anyone with git can recompute it.
        Kind::GitTree { tree, .. } => json!({ "gitTree": tree }),
        Kind::Manifest { .. } => json!({
            MANIFEST_DIGEST_KEY: r.artifact.digest().trim_start_matches("sha256:"),
        }),
    };
    json!({
        "_type": STATEMENT_TYPE,
        "subject": [{ "name": r.contract.contract.key.project, "digest": digest }],
        "predicateType": PREDICATE_TYPE,
        "predicate": {
            "verdict": r.record,
            "contract": r.contract_record,
            "evidence": r.evidence_records,
        },
    })
}
