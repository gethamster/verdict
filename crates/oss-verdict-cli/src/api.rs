//! One client for the oss-verdict HTTP API, in process or remote.
//!
//! Every reply is checked at this boundary. A body that is not JSON, or a 404
//! that is not the service's own "not found", is an error rather than an empty
//! result, so a wrong `--server` URL can never look like "no verdict yet".

use crate::{Error, Result};
use axum::body::Body;
use axum::http::{Method, Request};
use http_body_util::BodyExt;
use oss_verdict_store::{MemStore, PgStore};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

pub struct Api(Transport);

enum Transport {
    /// The service's router, called in this process.
    Local(axum::Router),
    /// A running service.
    Remote { http: reqwest::Client, base: String },
}

/// The outcome of a write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// Stored now, or replayed from an identical earlier request.
    Done,
    /// The service already holds a different record under this identity.
    Conflict(String),
}

impl Api {
    /// In memory: nothing is kept after the process exits.
    pub fn memory() -> Self {
        Self(Transport::Local(oss_verdict_server::app(Arc::new(
            MemStore::new(),
        ))))
    }

    /// In process over Postgres, applying migrations first.
    pub async fn postgres(url: &str) -> Result<Self> {
        let unavailable = |e: oss_verdict_store::StoreError| Error::Unavailable(e.to_string());
        let store = PgStore::connect(url).await.map_err(unavailable)?;
        store.migrate().await.map_err(unavailable)?;
        Ok(Self(Transport::Local(oss_verdict_server::app(Arc::new(
            store,
        )))))
    }

    /// A running service at `base`. Requests time out, and redirects are
    /// not followed, because a redirected POST would silently become a GET.
    pub fn remote(base: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Error::Local(format!("HTTP client: {e}")))?;
        Ok(Self(Transport::Remote {
            http,
            base: base.trim_end_matches('/').to_owned(),
        }))
    }

    /// The record at `path`, or `None` when the service says it does not exist.
    pub async fn get(&self, path: &str, what: &'static str) -> Result<Option<Value>> {
        let reply = self.send(Method::GET, path, None).await?;
        match reply.status {
            200 => reply.json(what).map(Some),
            404 if reply.error_code() == Some("not_found") => Ok(None),
            _ => Err(reply.fail(what)),
        }
    }

    /// POST with an Idempotency-Key derived from the path and body, so sending
    /// the same request again is a replay rather than a second write.
    pub async fn post(&self, path: &str, body: &Value, what: &'static str) -> Result<Written> {
        let reply = self
            .send(Method::POST, path, Some(body.to_string()))
            .await?;
        match reply.status {
            200..=299 => Ok(Written::Done),
            409 => Ok(Written::Conflict(reply.message())),
            _ => Err(reply.fail(what)),
        }
    }

    async fn send(&self, method: Method, path: &str, body: Option<String>) -> Result<Reply> {
        let key = body.as_deref().map(|b| idempotency_key(path, b));
        match &self.0 {
            Transport::Local(app) => {
                let mut req = Request::builder().method(method).uri(path);
                if let Some(k) = &key {
                    req = req
                        .header("idempotency-key", k)
                        .header("content-type", "application/json");
                }
                let req = req
                    .body(body.map(Body::from).unwrap_or_else(Body::empty))
                    .map_err(|e| Error::Usage(format!("bad request path {path}: {e}")))?;
                let res = match app.clone().oneshot(req).await {
                    Ok(res) => res,
                    Err(never) => match never {},
                };
                let status = res.status().as_u16();
                let bytes = res
                    .into_body()
                    .collect()
                    .await
                    .map_err(|e| Error::Unavailable(e.to_string()))?
                    .to_bytes()
                    .to_vec();
                Ok(Reply { status, bytes })
            }
            Transport::Remote { http, base } => {
                let url = format!("{base}{path}");
                let mut req = http.request(method, &url);
                if let (Some(k), Some(b)) = (&key, body) {
                    req = req
                        .header("idempotency-key", k)
                        .header("content-type", "application/json")
                        .body(b);
                }
                let unavailable = |e: reqwest::Error| Error::Unavailable(format!("{url}: {e}"));
                let res = req.send().await.map_err(unavailable)?;
                let status = res.status().as_u16();
                let bytes = res.bytes().await.map_err(unavailable)?.to_vec();
                Ok(Reply { status, bytes })
            }
        }
    }
}

/// Parse a record into a typed view, failing loudly on any mismatch.
pub fn parse<T: DeserializeOwned>(v: &Value, what: &'static str) -> Result<T> {
    T::deserialize(v).map_err(|e| Error::Protocol {
        what,
        detail: e.to_string(),
    })
}

struct Reply {
    status: u16,
    bytes: Vec<u8>,
}

impl Reply {
    fn json(&self, what: &'static str) -> Result<Value> {
        serde_json::from_slice(&self.bytes).map_err(|_| Error::Protocol {
            what,
            detail: format!(
                "HTTP {} with a body that is not JSON; is this an oss-verdict service?",
                self.status
            ),
        })
    }

    /// The service's error envelope, `{"error":{"code","message",...}}`.
    fn envelope(&self) -> Option<Value> {
        let v: Value = serde_json::from_slice(&self.bytes).ok()?;
        v.get("error").filter(|e| e["code"].is_string()).cloned()
    }

    fn error_code(&self) -> Option<&'static str> {
        // Only the codes the CLI acts on.
        match self.envelope()?["code"].as_str()? {
            "not_found" => Some("not_found"),
            _ => None,
        }
    }

    fn message(&self) -> String {
        self.envelope()
            .and_then(|e| e["message"].as_str().map(str::to_owned))
            .unwrap_or_else(|| format!("HTTP {}", self.status))
    }

    fn fail(&self, what: &'static str) -> Error {
        match self.envelope() {
            Some(e) => Error::Api {
                what,
                status: self.status,
                message: e["message"].as_str().unwrap_or("").to_owned(),
            },
            None => Error::Protocol {
                what,
                detail: format!(
                    "HTTP {} without an oss-verdict error body; is this an oss-verdict service?",
                    self.status
                ),
            },
        }
    }
}

fn idempotency_key(path: &str, body: &str) -> String {
    let mut h = Sha256::new();
    h.update(path.as_bytes());
    h.update([0]);
    h.update(body.as_bytes());
    format!("ovcli-{}", &hex::encode(h.finalize())[..40])
}

/// Percent-encode one URL path or query component.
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
