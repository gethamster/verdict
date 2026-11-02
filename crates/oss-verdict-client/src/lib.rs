//! Typed Rust client (stub). No HTTP transport yet; TS/Python clients later.
//! The methods mirror the service's write/read surface (plan §3.1). Bodies are
//! passed as JSON so the client stays dependency-light (no store/sqlx); typing
//! them tightly is deferred to when the transport lands.

use oss_verdict_schema::digest::ContractInput;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("not implemented: {0}")]
    NotImplemented(&'static str),
}

#[derive(Debug, Clone)]
pub struct Client {
    pub base_url: String,
}

impl Client {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
        }
    }

    /// `POST /v1/contracts` — freeze a contract (with its obligations) under an
    /// Idempotency-Key.
    pub fn freeze_contract(
        &self,
        _input: &ContractInput,
        _author_model: &str,
        _idempotency_key: &str,
    ) -> Result<serde_json::Value, ClientError> {
        Err(ClientError::NotImplemented("Client::freeze_contract"))
    }

    /// `POST /v1/attempts` — register an Attempt.
    pub fn record_attempt(
        &self,
        _attempt: &serde_json::Value,
        _idempotency_key: &str,
    ) -> Result<serde_json::Value, ClientError> {
        Err(ClientError::NotImplemented("Client::record_attempt"))
    }

    /// `POST /v1/evidence` — attach Evidence to an obligation.
    pub fn attach_evidence(
        &self,
        _evidence: &serde_json::Value,
        _idempotency_key: &str,
    ) -> Result<serde_json::Value, ClientError> {
        Err(ClientError::NotImplemented("Client::attach_evidence"))
    }

    /// `POST /v1/verdicts` — issue a Verdict; the server computes the per-
    /// obligation states and the gate decision.
    pub fn issue_verdict(
        &self,
        _request: &serde_json::Value,
        _idempotency_key: &str,
    ) -> Result<serde_json::Value, ClientError> {
        Err(ClientError::NotImplemented("Client::issue_verdict"))
    }

    /// `GET /v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}`.
    pub fn get_verdict(
        &self,
        _tenant: &str,
        _project: &str,
        _thread: &str,
        _version: u32,
        _artifact_digest: &str,
    ) -> Result<serde_json::Value, ClientError> {
        Err(ClientError::NotImplemented("Client::get_verdict"))
    }

    pub fn health(&self) -> Result<serde_json::Value, ClientError> {
        Err(ClientError::NotImplemented("Client::health"))
    }
}
