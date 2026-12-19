//! One client for the oss-verdict HTTP API, in process or remote.
//!
//! Every reply is checked at this boundary. A body that is not JSON, or a 404
//! that is not the service's own "not found", is an error rather than an empty
//! result, so a wrong `--server` URL can never look like "no verdict yet". A
//! 409 is read by its error code.
//!
//! A running service is sent the bearer token in [`TOKEN_VAR`], if set; a
//! store in this process needs none.

use crate::{Error, Result};
use axum::body::Body;
use axum::http::{Method, Request};
use http_body_util::BodyExt;
use oss_verdict_store::MemStore;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

pub struct Api(Transport);

/// The variable holding the token sent to a running service. It is taken out
/// of every check's environment.
pub const TOKEN_VAR: &str = "OSS_VERDICT_TOKEN";

/// How long a write waits for an identical request in flight elsewhere.
const IN_FLIGHT_WAIT: Duration = Duration::from_secs(5);

/// How long a write whose reply was lost waits before each time it is sent
/// again; after the last, it gives up.
const SEND_AGAIN_AFTER: [Duration; 3] = [
    Duration::from_millis(200),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

enum Transport {
    /// The service's router over a store opened in this process.
    Memory {
        app: axum::Router,
        store: Arc<dyn oss_verdict_store::Store>,
        label: String,
    },
    /// A running service.
    Remote {
        http: reqwest::Client,
        base: String,
        token: Option<Token>,
    },
}

/// The token sent to a running service.
struct Token {
    /// `Authorization: Bearer <token>`.
    header: reqwest::header::HeaderValue,
    /// The token itself, to take out of anything the service sends back.
    text: String,
}

/// How to make a token, for the errors that need one.
const MAKE_ONE: &str =
    "make one with: printf 'ovt_%s\\n' \"$(openssl rand -base64 33 | tr '+/' '-_')\"";

/// What replaces the token in anything the service sends back.
const REDACTED: &[u8] = b"[OSS_VERDICT_TOKEN]";

/// The outcome of a write.
#[must_use]
#[derive(Debug, Clone, PartialEq)]
pub enum Written {
    /// Stored now; the reply body (a replay's body says only that it replayed).
    Done(Value),
    /// The service already holds a different record under this identity.
    Conflict(String),
}

impl Written {
    /// The stored reply, or the conflict as an error.
    pub fn stored(self, what: &'static str) -> Result<Value> {
        match self {
            Self::Done(v) => Ok(v),
            Self::Conflict(message) => Err(Error::Api {
                what,
                status: 409,
                code: "conflict".into(),
                message,
            }),
        }
    }
}

impl Api {
    /// In memory: nothing is kept after the process exits.
    pub fn memory() -> Self {
        Self::local(Arc::new(MemStore::new()), "memory")
    }

    /// The service's own router over `store`, called in this process: the
    /// same rules as a running service, with no network in between.
    pub fn local(store: Arc<dyn oss_verdict_store::Store>, label: &str) -> Self {
        Self::local_with_facts(store, None, label)
    }

    /// [`Self::local`] over a store that also keeps trace facts.
    pub fn local_with_facts(
        store: Arc<dyn oss_verdict_store::Store>,
        facts: Option<Arc<dyn oss_verdict_store::FactStore>>,
        label: &str,
    ) -> Self {
        Self(Transport::Memory {
            app: oss_verdict_server::app_with_facts(store.clone(), facts, None),
            store,
            label: label.to_owned(),
        })
    }

    /// Where the records are, safe to print.
    pub fn label(&self) -> String {
        match &self.0 {
            Transport::Memory { label, .. } => label.clone(),
            Transport::Remote { base, .. } => oss_verdict_store::redact_url(base),
        }
    }

    /// Release a local store, so its file is complete on its own. An error
    /// says why it is not; the records are kept either way.
    pub async fn close(&self) -> Result<()> {
        match &self.0 {
            Transport::Memory { store, label, .. } => store
                .close()
                .await
                .map_err(|e| Error::Local(format!("{label}: {e}"))),
            Transport::Remote { .. } => Ok(()),
        }
    }

    /// A running service at `base`, sent the token in [`TOKEN_VAR`] if it is
    /// set and not empty. A token that is not one is refused here, before any
    /// request. Requests time out, and redirects are not followed, because a
    /// redirected POST would silently become a GET (and the token must go
    /// nowhere else).
    pub fn remote(base: &str) -> Result<Self> {
        let token = match std::env::var(TOKEN_VAR) {
            Ok(t) => Some(t).filter(|t| !t.is_empty()),
            Err(std::env::VarError::NotPresent) => None,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(Error::Usage(format!(
                    "${TOKEN_VAR} is not a token: it is not valid text; {MAKE_ONE}"
                )))
            }
        };
        let token = token
            .map(|text| {
                if let Some(problem) = oss_verdict_server::auth::token_problem(&text) {
                    return Err(Error::Usage(format!(
                        "${TOKEN_VAR} is not a token: {problem}; {MAKE_ONE}"
                    )));
                }
                let mut header = reqwest::header::HeaderValue::from_str(&format!("Bearer {text}"))
                    .map_err(|_| {
                        Error::Usage(format!(
                            "${TOKEN_VAR} cannot be sent in an HTTP header: it has a \
                                 control or non-ASCII character; {MAKE_ONE}"
                        ))
                    })?;
                header.set_sensitive(true);
                Ok(Token { header, text })
            })
            .transpose()?;
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Error::Local(format!("HTTP client: {e}")))?;
        Ok(Self(Transport::Remote {
            http,
            base: base.trim_end_matches('/').to_owned(),
            token,
        }))
    }

    /// The record at `path`, or `None` when the service says it does not exist.
    pub async fn get(&self, path: &str, what: &'static str) -> Result<Option<Value>> {
        let reply = self.send(Method::GET, path, None).await?;
        match reply.status {
            200 => reply.json(what).map(Some),
            404 if reply.code().as_deref() == Some("not_found") => Ok(None),
            _ => Err(self.fail(&reply, what)),
        }
    }

    /// POST with an Idempotency-Key derived from the path and body, so sending
    /// the same request again is a replay rather than a second write.
    ///
    /// When a running service's reply is lost (the connection failed after
    /// the request was sent, or the reply could not be read), the service may
    /// have stored the write. The same request is then sent again, a few
    /// times, a short wait apart: the service answers a replay if it stored
    /// the first, and stores this one if it did not, so nothing is stored
    /// twice. A service that stays out of reach is an error.
    pub async fn post(
        &self,
        path: &str,
        body: &impl Serialize,
        what: &'static str,
    ) -> Result<Written> {
        let body = serde_json::to_string(body).map_err(|e| Error::Protocol {
            what,
            detail: format!("encoding the request: {e}"),
        })?;
        // An identical request in flight elsewhere (another process sending
        // the same write) finishes in moments: wait for it, then read its
        // outcome as a replay.
        let mut started = std::time::Instant::now();
        // The first reply that was lost, and how often the request was sent
        // again since.
        let mut lost: Option<String> = None;
        let mut again = 0;
        loop {
            let reply = match self.send(Method::POST, path, Some(body.clone())).await {
                Ok(reply) => reply,
                Err(e) if self.may_have_arrived(&e, lost.is_some()) => {
                    let Some(wait) = SEND_AGAIN_AFTER.get(again) else {
                        return Err(Error::Unavailable(format!(
                            "{what}: the reply was lost ({}) and the service did not answer                              the same request sent again {again} times, so whether it was                              stored is not known; run the command again to find out",
                            lost.unwrap_or_else(|| reason(&e))
                        )));
                    };
                    lost.get_or_insert_with(|| reason(&e));
                    tokio::time::sleep(*wait).await;
                    again += 1;
                    started = std::time::Instant::now();
                    continue;
                }
                Err(e) => return Err(e),
            };
            match (reply.status, reply.code().as_deref()) {
                (200..=299, _) => return reply.json(what).map(Written::Done),
                (409, Some("conflict")) => return Ok(Written::Conflict(reply.message())),
                (409, Some("idempotency_in_progress")) if started.elapsed() < IN_FLIGHT_WAIT => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                (409, Some("idempotency_in_progress")) => {
                    return Err(Error::Unavailable(format!(
                        "the service is still handling an identical request ({what}); retry \
                         shortly"
                    )))
                }
                _ => return Err(self.fail(&reply, what)),
            }
        }
    }

    /// Whether the service may have received a write that failed with `e`:
    /// it was sent to a running service and no reply came back whole. A
    /// service that could not be reached at all received nothing, unless an
    /// earlier try already lost its reply (`lost`).
    fn may_have_arrived(&self, e: &Error, lost: bool) -> bool {
        matches!(self.0, Transport::Remote { .. })
            && match e {
                Error::Unavailable(_) => true,
                Error::NoService(_) => lost,
                _ => false,
            }
    }

    async fn send(&self, method: Method, path: &str, body: Option<String>) -> Result<Reply> {
        let key = body.as_deref().map(|b| idempotency_key(path, b));
        match &self.0 {
            Transport::Memory { app, .. } => {
                let mut req = Request::builder().method(method).uri(path);
                if let Some(k) = &key {
                    req = req
                        .header("idempotency-key", k)
                        .header("content-type", "application/json");
                }
                let req = req
                    .body(body.map(Body::from).unwrap_or_else(Body::empty))
                    .map_err(|e| Error::Protocol {
                        what: "building a request",
                        detail: format!("{path}: {e}"),
                    })?;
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
            Transport::Remote { http, base, token } => {
                let url = format!("{base}{path}");
                let mut req = http.request(method, &url);
                if let Some(t) = token {
                    req = req.header(reqwest::header::AUTHORIZATION, t.header.clone());
                }
                if let (Some(k), Some(b)) = (&key, body) {
                    req = req
                        .header("idempotency-key", k)
                        .header("content-type", "application/json")
                        .body(b);
                }
                let unavailable = |e: reqwest::Error| {
                    let shown = oss_verdict_store::redact_url(base);
                    if e.is_connect() {
                        Error::NoService(shown)
                    } else {
                        Error::Unavailable(format!("{shown}: {}", cause(&e)))
                    }
                };
                let res = req.send().await.map_err(unavailable)?;
                let status = res.status().as_u16();
                let mut bytes = res.bytes().await.map_err(unavailable)?.to_vec();
                // Nothing the service sends back is shown with the token in it.
                if let Some(t) = token {
                    bytes = redact(&bytes, t.text.as_bytes());
                }
                Ok(Reply { status, bytes })
            }
        }
    }

    /// Why a request failed. A service that refuses the token (401 or 403)
    /// gets one line saying what to fix: there is no token, the service does
    /// not know it, or what its credential does not allow.
    fn fail(&self, reply: &Reply, what: &'static str) -> Error {
        let Transport::Remote { base, token, .. } = &self.0 else {
            return reply.fail(what);
        };
        if !matches!(reply.status, 401 | 403) {
            return reply.fail(what);
        }
        let at = oss_verdict_store::redact_url(base);
        Error::Refused(match (reply.status, token) {
            (_, None) => format!("{what}: the service at {at} needs a token: set ${TOKEN_VAR}"),
            (401, Some(_)) => format!(
                "{what}: the token in ${TOKEN_VAR} is unknown to the service at {at}: its \
                 SHA-256 must be a token_sha256 in the service's OSS_VERDICT_CREDENTIALS, which \
                 it reads when it starts (restart it after a change)"
            ),
            _ => format!(
                "{what}: the service at {at} refused the token in ${TOKEN_VAR}: {}",
                reply.message()
            ),
        })
    }
}

impl Api {
    /// Refuse a running service that cannot record a run in one request
    /// (`POST /v1/runs`), which `GET /health` says it can. A store in this
    /// process always can.
    pub async fn can_record_runs(&self) -> Result<()> {
        let what = "asking the service what it can do";
        let Transport::Remote { base, .. } = &self.0 else {
            return Ok(());
        };
        let reply = self.send(Method::GET, "/health", None).await?;
        if reply.status != 200 {
            return Err(self.fail(&reply, what));
        }
        let can = reply.json(what)?["features"]
            .as_array()
            .is_some_and(|f| f.iter().any(|f| f == oss_verdict_server::health::RUNS));
        if can {
            Ok(())
        } else {
            Err(Error::OldService(oss_verdict_store::redact_url(base)))
        }
    }

    /// Who the service says the token belongs to: `None` for a store in this
    /// process, or a service that does not authenticate (or predates
    /// `/v1/whoami`).
    pub async fn whoami(&self) -> Result<Option<WhoAmI>> {
        let what = "asking the service who the token belongs to";
        if let Transport::Memory { .. } = self.0 {
            return Ok(None);
        }
        let reply = self.send(Method::GET, "/v1/whoami", None).await?;
        match reply.status {
            200 => parse(&reply.json(what)?, what).map(Some),
            404 => Ok(None),
            _ => Err(self.fail(&reply, what)),
        }
    }
}

/// The credential a token belongs to, from `GET /v1/whoami`.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct WhoAmI {
    pub caller_id: String,
    pub tenant_id: String,
    pub allowed_operations: Vec<String>,
    /// The environments it may write attempts, evidence and verdicts for;
    /// `None` for any.
    pub environments: Option<Vec<String>>,
}

/// `bytes` with every `token` in them replaced.
fn redact(bytes: &[u8], token: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = memchr::memmem::find(rest, token) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(REDACTED);
        rest = &rest[at + token.len()..];
    }
    out.extend_from_slice(rest);
    out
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
                "HTTP {}. The response is not JSON. Check the Verdict server address.",
                self.status
            ),
        })
    }

    /// The service's error envelope, `{"error":{"code","message",...}}`.
    fn envelope(&self) -> Option<Value> {
        let v: Value = serde_json::from_slice(&self.bytes).ok()?;
        v.get("error").filter(|e| e["code"].is_string()).cloned()
    }

    fn code(&self) -> Option<String> {
        Some(self.envelope()?["code"].as_str()?.to_owned())
    }

    fn message(&self) -> String {
        self.envelope()
            .and_then(|e| e["message"].as_str().map(str::to_owned))
            .unwrap_or_else(|| format!("HTTP {}", self.status))
    }

    fn fail(&self, what: &'static str) -> Error {
        // The service, or a proxy in front of it, cannot serve right now.
        if self.status == 503 && self.code().as_deref() == Some("store_unavailable") {
            return Error::Unavailable(format!("{what}: the store is busy or down; retry shortly"));
        }
        if matches!(self.status, 502..=504) {
            return Error::Unavailable(format!(
                "{what}: HTTP {} ({}); retry shortly",
                self.status,
                self.message()
            ));
        }
        match self.envelope() {
            Some(e) => Error::Api {
                what,
                status: self.status,
                code: e["code"].as_str().unwrap_or("").to_owned(),
                message: e["message"].as_str().unwrap_or("").to_owned(),
            },
            None => Error::Protocol {
                what,
                detail: if crate::command::public() {
                    format!("HTTP {}. Check the Verdict server address.", self.status)
                } else {
                    format!("HTTP {} without an oss-verdict error body; is this an oss-verdict service?", self.status)
                },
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
    use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
    // Everything but the unreserved characters, and `:` (as in `sha256:`).
    const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~')
        .remove(b':');
    utf8_percent_encode(s, SEGMENT).to_string()
}

/// Why a request got no reply, without the error's own lead-in.
fn reason(e: &Error) -> String {
    match e {
        Error::Unavailable(why) => why.clone(),
        e => e.to_string(),
    }
}

/// The innermost cause of an HTTP error, without the library's wrapping.
fn cause(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "did not answer in time".into();
    }
    let mut inner: &dyn std::error::Error = e;
    while let Some(next) = inner.source() {
        inner = next;
    }
    inner.to_string()
}
