//! Typed Rust client (stub). No HTTP transport yet; TS/Python clients later.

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

    /// `POST /v1/contracts` with an Idempotency-Key.
    pub fn freeze_contract(
        &self,
        _input: &ContractInput,
        _author_model: &str,
        _idempotency_key: &str,
    ) -> Result<serde_json::Value, ClientError> {
        Err(ClientError::NotImplemented("Client::freeze_contract"))
    }

    pub fn health(&self) -> Result<serde_json::Value, ClientError> {
        Err(ClientError::NotImplemented("Client::health"))
    }
}
