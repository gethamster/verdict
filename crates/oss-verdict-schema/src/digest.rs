//! Eval-contract digest: SHA-256 over a domain-separated, versioned JCS
//! envelope. The domain tag is deliberately independent of the repo name.

use crate::jcs::{self, JcsError};
use crate::obligation::{self, Obligation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Domain separator, prepended (with a NUL) to the canonical bytes. It keeps
/// the project's original name: changing it would change every digest.
pub const DOMAIN: &str = "supabuild.eval-contract";
/// Envelope version; bump on any change to what goes into the digest.
pub const DIGEST_VERSION: u32 = 1;

/// Everything that identifies a frozen contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContractInput {
    pub tenant: String,
    pub project: String,
    pub thread: String,
    pub version: u32,
    /// Checks as opaque JSON (the catalogue of evidence producers the runner
    /// interprets). Deliberately untyped; the typed Obligation layer rides
    /// beside it in `obligations`.
    pub checks: serde_json::Value,
    /// Typed obligations. Additive and skip-if-empty: a contract
    /// with none serializes without the key, so every contract frozen without obligations keeps its
    /// existing digest and `DIGEST_VERSION` stays 1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub obligations: Vec<Obligation>,
    pub decision_refs: Vec<String>,
    /// path -> sha256 hex of test/fixture files the contract depends on.
    pub content_hashes: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DigestError {
    #[error(transparent)]
    Jcs(#[from] JcsError),
    #[error("invalid contract input: {0}")]
    Shape(String),
}

/// `sha256:<hex>` digest of a contract. A malformed obligation set (e.g.
/// duplicate ids) is rejected here, so it is never silently frozen.
pub fn contract_digest(input: &ContractInput) -> Result<String, DigestError> {
    obligation::validate_obligations(&input.obligations)
        .map_err(|e| DigestError::Shape(e.to_string()))?;
    let body = serde_json::to_value(input).map_err(|e| DigestError::Shape(e.to_string()))?;
    digest_value(&body)
}

/// Digest raw JSON bytes of a contract input. Duplicate keys are rejected.
pub fn contract_digest_bytes(raw: &[u8]) -> Result<String, DigestError> {
    let v = jcs::parse_strict(raw)?;
    let input: ContractInput =
        serde_json::from_value(v).map_err(|e| DigestError::Shape(e.to_string()))?;
    contract_digest(&input)
}

fn digest_value(body: &serde_json::Value) -> Result<String, DigestError> {
    let envelope = serde_json::json!({ "digest_version": DIGEST_VERSION, "contract": body });
    let canon = jcs::canonicalize(&envelope)?;
    let mut h = Sha256::new();
    h.update(DOMAIN.as_bytes());
    h.update([0u8]);
    h.update(canon.as_bytes());
    Ok(format!("sha256:{}", hex::encode(h.finalize())))
}
