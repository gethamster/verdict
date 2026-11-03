//! One client for the oss-verdict HTTP API, in process or remote.

use crate::{Error, Result};
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use oss_verdict_store::{MemStore, PgStore};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tower::ServiceExt;

pub enum Api {
    /// The service's router, called in this process.
    Local(axum::Router),
    /// A running service.
    Remote { http: reqwest::Client, base: String },
}

/// A response: status code and JSON body (`Null` when the body is empty).
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The error envelope's message, or the raw body.
    pub fn message(&self) -> String {
        self.body["error"]["message"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| self.body.to_string())
    }

    pub fn fail(&self, what: &'static str) -> Error {
        Error::Api {
            what,
            status: self.status,
            message: self.message(),
        }
    }
}

impl Api {
    /// In memory: nothing is kept after the process exits.
    pub fn memory() -> Self {
        Self::Local(oss_verdict_server::app(Arc::new(MemStore::new())))
    }

    /// In process over Postgres, applying migrations first.
    pub async fn postgres(url: &str) -> Result<Self> {
        let store = PgStore::connect(url)
            .await
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        store
            .migrate()
            .await
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        Ok(Self::Local(oss_verdict_server::app(Arc::new(store))))
    }

    pub fn remote(base: &str) -> Self {
        Self::Remote {
            http: reqwest::Client::new(),
            base: base.trim_end_matches('/').to_owned(),
        }
    }

    pub async fn get(&self, path: &str) -> Result<Reply> {
        self.send("GET", path, None).await
    }

    /// POST with an Idempotency-Key derived from the path and body, so sending
    /// the same request again is a replay rather than a second write.
    pub async fn post(&self, path: &str, body: &Value) -> Result<Reply> {
        self.send("POST", path, Some(body.to_string())).await
    }

    async fn send(&self, method: &str, path: &str, body: Option<String>) -> Result<Reply> {
        let key = body.as_deref().map(|b| idempotency_key(path, b));
        let (status, bytes) = match self {
            Self::Local(app) => {
                let mut req = Request::builder().method(method).uri(path);
                if let Some(k) = &key {
                    req = req
                        .header("idempotency-key", k)
                        .header("content-type", "application/json");
                }
                let req = req
                    .body(body.map(Body::from).unwrap_or_else(Body::empty))
                    .map_err(|e| Error::Usage(format!("bad request path {path}: {e}")))?;
                let res = app
                    .clone()
                    .oneshot(req)
                    .await
                    .expect("router is infallible");
                let status = res.status().as_u16();
                let bytes = res
                    .into_body()
                    .collect()
                    .await
                    .map_err(|e| Error::Unavailable(e.to_string()))?
                    .to_bytes();
                (status, bytes.to_vec())
            }
            Self::Remote { http, base } => {
                let url = format!("{base}{path}");
                let mut req = match method {
                    "GET" => http.get(&url),
                    _ => http.post(&url),
                };
                if let (Some(k), Some(b)) = (&key, body) {
                    req = req
                        .header("idempotency-key", k)
                        .header("content-type", "application/json")
                        .body(b);
                }
                let res = req
                    .send()
                    .await
                    .map_err(|e| Error::Unavailable(format!("{url}: {e}")))?;
                let status = res.status().as_u16();
                let bytes = res
                    .bytes()
                    .await
                    .map_err(|e| Error::Unavailable(format!("{url}: {e}")))?;
                (status, bytes.to_vec())
            }
        };
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        Ok(Reply { status, body })
    }
}

fn idempotency_key(path: &str, body: &str) -> String {
    let mut h = Sha256::new();
    h.update(path.as_bytes());
    h.update([0]);
    h.update(body.as_bytes());
    format!("ovcli-{}", &hex::encode(h.finalize())[..40])
}

/// Percent-encode one URL path segment.
pub fn segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
