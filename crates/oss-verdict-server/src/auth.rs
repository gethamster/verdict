//! Bearer-token authentication. Each credential binds one token, kept only as
//! its SHA-256, to one caller in one organization, with the operations it may
//! perform.
//!
//! [`crate::app_with_credentials`] puts every route but `/health` behind
//! [`Credentials`]; [`crate::app`] serves without them. Identity comes from the
//! credential, never from the request: a request may name only the
//! credential's organization, and a write records the credential's caller as
//! its principal, whatever the body says.

use crate::{error::ApiError, idempotency, request_id::RequestId};
use axum::{
    body::Body,
    extract::{FromRequestParts, MatchedPath, Query, RawPathParams, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use subtle::ConstantTimeEq;

/// The issuer of every principal a credential records: a write made with one
/// records `principal_issuer` = `oss-verdict` and `principal_subject` = the
/// credential's `caller_id`.
pub const ISSUER: &str = "oss-verdict";

/// The variable the binary reads credentials from, named in their errors.
pub const VAR: &str = "OSS_VERDICT_CREDENTIALS";

const FIELDS: [&str; 4] = [
    "caller_id",
    "tenant_id",
    "token_sha256",
    "allowed_operations",
];

/// Something a credential may be allowed to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// Every `GET` route but `/health`.
    Read,
    /// `POST /v1/contracts`
    ContractFreeze,
    /// `POST /v1/attempts`
    AttemptWrite,
    /// `POST /v1/evidence`
    EvidenceWrite,
    /// `POST /v1/verdicts`
    VerdictIssue,
    /// `POST /v1/outcomes`
    OutcomeWrite,
}

impl Operation {
    pub const ALL: [Self; 6] = [
        Self::Read,
        Self::ContractFreeze,
        Self::AttemptWrite,
        Self::EvidenceWrite,
        Self::VerdictIssue,
        Self::OutcomeWrite,
    ];

    /// The name a credential lists it by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::ContractFreeze => "contract:freeze",
            Self::AttemptWrite => "attempt:write",
            Self::EvidenceWrite => "evidence:write",
            Self::VerdictIssue => "verdict:issue",
            Self::OutcomeWrite => "outcome:write",
        }
    }

    /// The operation a request needs, by its method and the route it matched;
    /// `None` for one no operation allows.
    fn of(method: &Method, route: &str) -> Option<Self> {
        if method == Method::GET || method == Method::HEAD {
            return Some(Self::Read);
        }
        if method != Method::POST {
            return None;
        }
        Some(match route {
            "/v1/contracts" => Self::ContractFreeze,
            "/v1/attempts" => Self::AttemptWrite,
            "/v1/evidence" => Self::EvidenceWrite,
            "/v1/verdicts" => Self::VerdictIssue,
            "/v1/outcomes" => Self::OutcomeWrite,
            _ => return None,
        })
    }
}

/// Who a request comes from: the credential its token matched.
#[derive(Debug, Clone)]
pub struct Caller {
    pub caller_id: String,
    pub tenant_id: String,
    operations: Vec<Operation>,
}

struct Grant {
    caller: Caller,
    token_sha256: [u8; 32],
}

/// The service's credentials. Built only by [`Credentials::parse`], so there
/// is at least one, each is complete, and no two share a token.
pub struct Credentials(Vec<Grant>);

impl Credentials {
    /// Read the JSON array of `{"caller_id", "tenant_id", "token_sha256",
    /// "allowed_operations"}`. Anything empty, malformed, unknown or shared
    /// is an error naming the credential and the problem, never a token.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(raw) else {
            return Err(format!(
                "{VAR} must be a JSON array of credentials, each with {}",
                FIELDS.join(", ")
            ));
        };
        if entries.is_empty() {
            return Err(format!(
                "{VAR} is an empty array; it needs at least one credential"
            ));
        }
        let empty: [u8; 32] = Sha256::digest(b"").into();
        let mut grants: Vec<Grant> = Vec::with_capacity(entries.len());
        for (i, entry) in entries.iter().enumerate() {
            let bad = |problem: &str| format!("{VAR}: credential {} {problem}", i + 1);
            let Value::Object(o) = entry else {
                return Err(bad("is not a JSON object"));
            };
            if o.len() != FIELDS.len() || !o.keys().all(|k| FIELDS.contains(&k.as_str())) {
                return Err(bad(&format!(
                    "must have exactly the fields {}",
                    FIELDS.join(", ")
                )));
            }
            let id = |field: &str| {
                o[field]
                    .as_str()
                    .filter(|s| id_ok(s))
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        bad(&format!(
                            "has a {field} that is not 1 to 255 characters without spaces or \
                             control characters"
                        ))
                    })
            };
            let caller_id = id("caller_id")?;
            let tenant_id = id("tenant_id")?;
            let token_sha256 = o["token_sha256"].as_str().and_then(digest).ok_or_else(|| {
                bad(
                    "has a token_sha256 that is not 64 lowercase hex digits (the SHA-256 of \
                     the token, never the token itself)",
                )
            })?;
            if token_sha256 == empty {
                return Err(bad("has the SHA-256 of an empty token"));
            }
            if let Some(j) = grants.iter().position(|g| g.token_sha256 == token_sha256) {
                return Err(format!(
                    "{VAR}: credentials {} and {} have the same token_sha256; give each its \
                     own token",
                    j + 1,
                    i + 1
                ));
            }
            let Some(listed) = o["allowed_operations"].as_array().filter(|a| !a.is_empty()) else {
                return Err(bad("has no allowed_operations: list at least one"));
            };
            let mut operations = Vec::with_capacity(listed.len());
            for op in listed {
                let name = op.as_str().unwrap_or_default();
                let Some(op) = Operation::ALL.into_iter().find(|o| o.name() == name) else {
                    let known: Vec<&str> = Operation::ALL.iter().map(|o| o.name()).collect();
                    return Err(bad(&format!(
                        "has an unknown operation{} in allowed_operations; the operations are {}",
                        shown(name),
                        known.join(", ")
                    )));
                };
                operations.push(op);
            }
            grants.push(Grant {
                caller: Caller {
                    caller_id,
                    tenant_id,
                    operations,
                },
                token_sha256,
            });
        }
        Ok(Self(grants))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The caller whose credential holds `token`: 32 to 4096 bytes without
    /// surrounding whitespace, compared by SHA-256 in constant time with every
    /// credential.
    fn caller(&self, token: &str) -> Option<&Caller> {
        if !(32..=4096).contains(&token.len()) || token.trim() != token {
            return None;
        }
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let mut found = None;
        for g in &self.0 {
            if bool::from(g.token_sha256.ct_eq(&digest)) {
                found = Some(&g.caller);
            }
        }
        found
    }
}

/// An organization or caller id: printable, without spaces, and short enough
/// to read.
fn id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// 64 lowercase hex digits as the 32 bytes they spell.
fn digest(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    hex::decode(s).ok()?.try_into().ok()
}

/// ` `name`` for an unknown operation that looks like one, so a token pasted
/// in the wrong place is never repeated.
fn shown(name: &str) -> String {
    let plain = |b: u8| b.is_ascii_lowercase() || matches!(b, b':' | b'_' | b'-');
    if !name.is_empty() && name.len() <= 32 && name.bytes().all(plain) {
        format!(" `{name}`")
    } else {
        String::new()
    }
}

/// The token of the one `Authorization: Bearer <token>` header.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    let value = value.to_str().ok()?;
    let scheme = value.get(..7)?;
    scheme.eq_ignore_ascii_case("bearer ").then(|| &value[7..])
}

fn request_id(req: &Request) -> String {
    req.extensions()
        .get::<RequestId>()
        .map(|r| r.0.clone())
        .unwrap_or_default()
}

fn unauthorized(why: &str, rid: &str) -> Response {
    tracing::warn!(request_id = rid, "refused: {why}");
    let mut res = ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", why, rid).into_response();
    res.headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    res
}

/// The outer layer: every request but `/health` needs a known token, and
/// carries its [`Caller`] on.
pub async fn authenticate(
    State(credentials): State<Arc<Credentials>>,
    mut req: Request,
    next: Next,
) -> Response {
    if req.uri().path() == "/health" {
        return next.run(req).await;
    }
    let found = match bearer(req.headers()) {
        None => Err("missing bearer token: send `Authorization: Bearer <token>`"),
        Some(token) => credentials.caller(token).cloned().ok_or("unknown token"),
    };
    match found {
        Ok(caller) => {
            req.extensions_mut().insert(caller);
            next.run(req).await
        }
        Err(why) => unauthorized(why, &request_id(&req)),
    }
}

/// The route layer: the caller's credential must allow the route's
/// operation, and every organization the request names (in its path, query
/// or body) must be the credential's. A write's principal is set to the
/// caller's, and its body is passed on as it was checked.
pub async fn authorize(req: Request, next: Next) -> Response {
    let rid = request_id(&req);
    match admit(req, &rid).await {
        Ok(req) => next.run(req).await,
        Err(refused) => refused,
    }
}

async fn admit(req: Request, rid: &str) -> Result<Request, Response> {
    let (mut parts, mut body) = req.into_parts();
    // `authenticate` runs before every route this layer is on.
    let Some(caller) = parts.extensions.get::<Caller>().cloned() else {
        return Err(unauthorized("missing bearer token", rid));
    };
    let route = parts
        .extensions
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default();
    let forbid = |why: String| {
        tracing::warn!(request_id = rid, caller = %caller.caller_id, "refused: {why}");
        ApiError::new(StatusCode::FORBIDDEN, "forbidden", why, rid).into_response()
    };
    let bad = |why: String| ApiError::bad_request(why, rid).into_response();
    let Some(op) = Operation::of(&parts.method, &route) else {
        return Err(forbid(format!(
            "no operation allows {} {route}",
            parts.method
        )));
    };
    if !caller.operations.contains(&op) {
        return Err(forbid(format!(
            "the token's credential does not allow `{}`",
            op.name()
        )));
    }

    // Every organization the request names, wherever it names one.
    let mut named = Vec::new();
    let params = RawPathParams::from_request_parts(&mut parts, &())
        .await
        .map_err(|e| bad(e.body_text()))?;
    named.extend(
        params
            .iter()
            .filter(|(k, _)| *k == "tenant")
            .map(|(_, v)| v.to_owned()),
    );
    let Query(query) =
        Query::<Vec<(String, String)>>::try_from_uri(&parts.uri).map_err(|e| bad(e.body_text()))?;
    named.extend(
        query
            .into_iter()
            .filter(|(k, _)| k == "tenant")
            .map(|(_, v)| v),
    );
    if parts.method == Method::POST {
        let (_, mut json) = idempotency::json_object(body, rid).await?;
        for k in ["tenant", "tenant_id"] {
            match json.get(k) {
                None => {}
                Some(Value::String(t)) => named.push(t.clone()),
                Some(_) => return Err(bad(format!("`{k}` must be a string"))),
            }
        }
        if op != Operation::ContractFreeze {
            json.insert("principal_issuer".into(), ISSUER.into());
            json.insert("principal_subject".into(), caller.caller_id.clone().into());
        }
        // What the handler reads is exactly what was checked here.
        let bytes = serde_json::to_vec(&json)
            .map_err(|e| ApiError::corrupt("re-encoding a request body", e, rid).into_response())?;
        parts
            .headers
            .insert(header::CONTENT_LENGTH, bytes.len().into());
        body = Body::from(bytes);
    }
    // Traces carry no organization, so their routes name none.
    if named.is_empty() && !route.starts_with("/v1/traces/") {
        return Err(bad("`tenant` is required".into()));
    }
    if named.iter().any(|t| *t != caller.tenant_id) {
        return Err(forbid(
            "the token's credential is for another organization".into(),
        ));
    }
    Ok(Request::from_parts(parts, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "a-test-token-that-is-long-enough-0001";

    fn sha(token: &str) -> String {
        hex::encode(Sha256::digest(token.as_bytes()))
    }

    fn entry(hash: &str, ops: &[&str]) -> Value {
        serde_json::json!({
            "caller_id": "ci", "tenant_id": "acme", "token_sha256": hash,
            "allowed_operations": ops,
        })
    }

    fn parse(v: Value) -> Result<Credentials, String> {
        Credentials::parse(&v.to_string())
    }

    #[test]
    fn a_valid_list_parses() {
        let c = parse(serde_json::json!([
            entry(&sha(TOKEN), &["read", "evidence:write"]),
            entry(
                &sha("another-token-that-is-long-enough-02"),
                &["verdict:issue"]
            ),
        ]))
        .unwrap();
        assert_eq!(c.len(), 2);
        let caller = c.caller(TOKEN).unwrap();
        assert_eq!(
            (caller.caller_id.as_str(), caller.tenant_id.as_str()),
            ("ci", "acme")
        );
        assert_eq!(
            caller.operations,
            [Operation::Read, Operation::EvidenceWrite]
        );
        assert!(c.caller("a-test-token-that-is-long-enough-0002").is_none());
    }

    /// Each problem fails with a message that names it, and never repeats
    /// the token, even when the token is where its hash should be.
    #[test]
    fn every_bad_configuration_fails_and_names_the_problem() {
        let ok = sha(TOKEN);
        let empty = sha("");
        let cases: Vec<(String, &str)> =
            vec![
            ("".into(), "must be a JSON array"),
            ("{}".into(), "must be a JSON array"),
            ("[".into(), "must be a JSON array"),
            (format!("[{}] x", entry(&ok, &["read"])), "must be a JSON array"),
            ("[]".into(), "empty array"),
            ("[1]".into(), "credential 1 is not a JSON object"),
            (
                serde_json::json!([{"caller_id": "ci", "tenant_id": "acme", "token_sha256": ok}])
                    .to_string(),
                "must have exactly the fields",
            ),
            (
                serde_json::json!([{"caller_id": "ci", "tenant_id": "acme", "token_sha256": ok,
                    "allowed_operations": ["read"], "token": TOKEN}])
                .to_string(),
                "must have exactly the fields",
            ),
            (
                serde_json::json!([{"caller_id": "", "tenant_id": "acme", "token_sha256": ok,
                    "allowed_operations": ["read"]}])
                .to_string(),
                "caller_id",
            ),
            (
                serde_json::json!([{"caller_id": "ci", "tenant_id": "a b", "token_sha256": ok,
                    "allowed_operations": ["read"]}])
                .to_string(),
                "tenant_id",
            ),
            (
                serde_json::json!([entry(TOKEN, &["read"])]).to_string(),
                "64 lowercase hex",
            ),
            (
                serde_json::json!([entry(&ok.to_uppercase(), &["read"])]).to_string(),
                "64 lowercase hex",
            ),
            (
                serde_json::json!([entry(&ok[..63], &["read"])]).to_string(),
                "64 lowercase hex",
            ),
            (
                serde_json::json!([entry(&empty, &["read"])]).to_string(),
                "empty token",
            ),
            (
                serde_json::json!([entry(&ok, &["read"]), entry(&ok, &["evidence:write"])])
                    .to_string(),
                "credentials 1 and 2 have the same token_sha256",
            ),
            (
                serde_json::json!([entry(&ok, &[])]).to_string(),
                "no allowed_operations",
            ),
            (
                serde_json::json!([entry(&ok, &["read", "verdict:write"])]).to_string(),
                "unknown operation `verdict:write`",
            ),
            (
                serde_json::json!([entry(&ok, &[TOKEN])]).to_string(),
                "unknown operation in",
            ),
        ];
        for (raw, says) in cases {
            let err = match Credentials::parse(&raw) {
                Ok(_) => panic!("accepted {raw}"),
                Err(e) => e,
            };
            assert!(err.contains(says), "{raw}: {err}");
            assert!(err.starts_with(VAR), "{raw}: {err}");
            assert!(!err.contains(TOKEN), "{raw}: the token is in {err}");
        }
    }

    #[test]
    fn a_token_is_32_to_4096_bytes_without_surrounding_whitespace() {
        let tokens = [
            "x".repeat(31),
            "x".repeat(32),
            "x".repeat(4096),
            "x".repeat(4097),
            format!(" {}", "x".repeat(32)),
            format!("{} ", "x".repeat(32)),
            format!("{}\t", "x".repeat(32)),
        ];
        let entries: Vec<Value> = tokens.iter().map(|t| entry(&sha(t), &["read"])).collect();
        let c = parse(Value::Array(entries)).unwrap();
        let known: Vec<bool> = tokens.iter().map(|t| c.caller(t).is_some()).collect();
        assert_eq!(known, [false, true, true, false, false, false, false]);
    }

    #[test]
    fn only_one_bearer_header_is_read() {
        let mut h = HeaderMap::new();
        assert_eq!(bearer(&h), None);
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer abc"),
        );
        assert_eq!(bearer(&h), Some("abc"));
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("bearer abc"),
        );
        assert_eq!(bearer(&h), Some("abc"), "the scheme is case-insensitive");
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic abc"));
        assert_eq!(bearer(&h), None);
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer abc"),
        );
        h.append(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer def"),
        );
        assert_eq!(bearer(&h), None, "two headers are ambiguous");
    }

    #[test]
    fn each_write_route_needs_its_own_operation() {
        let post = |r| Operation::of(&Method::POST, r);
        assert_eq!(post("/v1/contracts"), Some(Operation::ContractFreeze));
        assert_eq!(post("/v1/attempts"), Some(Operation::AttemptWrite));
        assert_eq!(post("/v1/evidence"), Some(Operation::EvidenceWrite));
        assert_eq!(post("/v1/verdicts"), Some(Operation::VerdictIssue));
        assert_eq!(post("/v1/outcomes"), Some(Operation::OutcomeWrite));
        assert_eq!(post("/v1/elsewhere"), None);
        assert_eq!(Operation::of(&Method::PUT, "/v1/contracts"), None);
        assert_eq!(
            Operation::of(&Method::GET, "/v1/evidence"),
            Some(Operation::Read)
        );
    }
}
