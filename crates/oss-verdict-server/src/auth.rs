//! Bearer-token authentication. Each credential binds one token, kept only as
//! its SHA-256, to one caller in one organization, with the operations it may
//! perform and, optionally, the environments it may write for.
//!
//! [`crate::app_with_credentials`] puts every route but `/health` behind
//! [`Credentials`]; [`crate::app`] serves without them. Identity comes from the
//! credential, never from the request: a request may name only the
//! credential's organization (and environments), and a write records the
//! credential's caller as its principal, whatever the body says.

use crate::{error::ApiError, idempotency, request_id::RequestId};
use axum::{
    body::Body,
    extract::{FromRequestParts, MatchedPath, Query, RawPathParams, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Extension, Json,
};
use oss_verdict_schema::verdict::environment_id_problem;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use subtle::ConstantTimeEq;

/// The issuer of every principal a credential records: a write made with one
/// records `principal_issuer` = `oss-verdict` and `principal_subject` = the
/// credential's `caller_id`. A service without credentials refuses it.
pub const ISSUER: &str = "oss-verdict";

/// The variable the binary reads credentials from, named in their errors.
pub const VAR: &str = "OSS_VERDICT_CREDENTIALS";

/// Every token starts with this.
pub const TOKEN_PREFIX: &str = "ovt_";

const FIELDS: [&str; 4] = [
    "caller_id",
    "tenant_id",
    "token_sha256",
    "allowed_operations",
];
/// May be left out: the credential then writes for any environment.
const ENVIRONMENTS: &str = "environments";

/// Something a credential may be allowed to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// Every `GET` route but `/health`, `/v1/whoami` and the trace routes.
    Read,
    /// `GET /v1/traces/...`. Traces carry no organization, so this reads
    /// every organization's.
    TracesRead,
    /// `POST /v1/contracts`
    ContractFreeze,
    /// `POST /v1/attempts`, and `POST /v1/runs` with the next two
    AttemptWrite,
    /// `POST /v1/evidence`, and `POST /v1/runs` with the other two
    EvidenceWrite,
    /// `POST /v1/verdicts`, and `POST /v1/runs` with the other two
    VerdictIssue,
    /// `POST /v1/runs` with a `redo`, on top of what recording a run needs:
    /// replacing a verdict with a new revision.
    VerdictRedo,
    /// `POST /v1/outcomes`
    OutcomeWrite,
}

impl Operation {
    pub const ALL: [Self; 8] = [
        Self::Read,
        Self::TracesRead,
        Self::ContractFreeze,
        Self::AttemptWrite,
        Self::EvidenceWrite,
        Self::VerdictIssue,
        Self::VerdictRedo,
        Self::OutcomeWrite,
    ];

    /// The name a credential lists it by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::TracesRead => "traces:read",
            Self::ContractFreeze => "contract:freeze",
            Self::AttemptWrite => "attempt:write",
            Self::EvidenceWrite => "evidence:write",
            Self::VerdictIssue => "verdict:issue",
            Self::VerdictRedo => "verdict:redo",
            Self::OutcomeWrite => "outcome:write",
        }
    }

    /// The operations a request needs, all of them, by its method and the
    /// route it matched; `None` for one no operation allows. Recording a run
    /// writes an attempt, evidence and a verdict, so it needs what each of
    /// their own routes does; one that redoes a verdict also needs
    /// [`Self::VerdictRedo`], which [`admit`] checks once it has the body.
    fn of(method: &Method, route: &str) -> Option<&'static [Self]> {
        if method == Method::GET || method == Method::HEAD {
            return Some(if route.starts_with("/v1/traces/") {
                &[Self::TracesRead]
            } else {
                &[Self::Read]
            });
        }
        if method != Method::POST {
            return None;
        }
        Some(match route {
            "/v1/contracts" => &[Self::ContractFreeze],
            "/v1/attempts" => &[Self::AttemptWrite],
            "/v1/evidence" => &[Self::EvidenceWrite],
            "/v1/verdicts" => &[Self::VerdictIssue],
            "/v1/change-verdicts" => &[Self::VerdictIssue],
            "/v1/runs" => &[Self::AttemptWrite, Self::EvidenceWrite, Self::VerdictIssue],
            "/v1/outcomes" => &[Self::OutcomeWrite],
            _ => return None,
        })
    }

    /// Whether a credential bound to environments may do this only for them.
    fn per_environment(self) -> bool {
        matches!(
            self,
            Self::AttemptWrite | Self::EvidenceWrite | Self::VerdictIssue | Self::VerdictRedo
        )
    }
}

/// Who a request comes from: the credential its token matched.
#[derive(Debug, Clone)]
pub struct Caller {
    pub caller_id: String,
    pub tenant_id: String,
    operations: Vec<Operation>,
    /// The environments its attempts, evidence and verdicts may be for;
    /// `None` for any.
    environments: Option<Vec<String>>,
    /// The credential itself (its token's SHA-256, in hex), so that two
    /// credentials of one caller are still told apart.
    pub(crate) credential: String,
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
    /// "allowed_operations"}`, each with optional `"environments"`. Anything
    /// empty, malformed, unknown or shared is an error naming the credential
    /// and the problem, never a token.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(raw) else {
            return Err(format!(
                "{VAR} must be a JSON array of credentials, each with {} (and optionally \
                 {ENVIRONMENTS}), on one line",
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
            let known = |k: &String| FIELDS.contains(&k.as_str()) || k == ENVIRONMENTS;
            if !FIELDS.iter().all(|f| o.contains_key(*f)) || !o.keys().all(known) {
                return Err(bad(&format!(
                    "must have the fields {}, and may have {ENVIRONMENTS}, but no other",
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
                            "has a {field} that is not 1 to 255 bytes without spaces or \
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
            let environments = match o.get(ENVIRONMENTS) {
                None | Some(Value::Null) => None,
                Some(Value::Array(envs)) if !envs.is_empty() => {
                    let mut out = Vec::with_capacity(envs.len());
                    for e in envs {
                        match e.as_str() {
                            Some(e) if environment_id_problem(e).is_none() => out.push(e.into()),
                            _ => {
                                return Err(bad(
                                    "has an environment that is not an environment id (text, \
                                     not blank, `.` or `..`, without control characters)",
                                ))
                            }
                        }
                    }
                    Some(out)
                }
                Some(_) => {
                    return Err(bad(&format!(
                        "has {ENVIRONMENTS} that is not a non-empty array; leave it out to \
                         allow every environment"
                    )))
                }
            };
            grants.push(Grant {
                caller: Caller {
                    caller_id,
                    tenant_id,
                    operations,
                    environments,
                    credential: hex::encode(token_sha256),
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

    /// The caller whose credential holds `token`, compared by SHA-256 in
    /// constant time with every credential. `token` must be well formed (see
    /// [`token_problem`]).
    fn caller(&self, token: &str) -> Option<&Caller> {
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

/// Why `token` cannot be a token: one starts with `ovt_`, is 32 to 4096
/// bytes, and has no whitespace around it.
pub fn token_problem(token: &str) -> Option<&'static str> {
    if token.trim() != token {
        Some("a token has no whitespace around it")
    } else if !token.starts_with(TOKEN_PREFIX) {
        Some("a token starts with `ovt_`")
    } else if !(32..=4096).contains(&token.len()) {
        Some("a token is 32 to 4096 bytes")
    } else {
        None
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
        None => Err("missing bearer token: send `Authorization: Bearer <token>`".to_owned()),
        Some(token) => match token_problem(token) {
            Some(problem) => Err(format!("malformed token: {problem}")),
            None => credentials.caller(token).cloned().ok_or_else(|| {
                format!(
                    "unknown token: its SHA-256 is not a token_sha256 in the service's {VAR}, \
                     which it reads when it starts"
                )
            }),
        },
    };
    match found {
        Ok(caller) => {
            req.extensions_mut().insert(caller);
            next.run(req).await
        }
        Err(why) => unauthorized(&why, &request_id(&req)),
    }
}

/// `GET /v1/whoami`: the credential the token belongs to. Any known token may
/// ask; a service without credentials answers 404.
pub async fn whoami(
    caller: Option<Extension<Caller>>,
    Extension(rid): Extension<RequestId>,
) -> Result<Json<Value>, ApiError> {
    let Some(Extension(c)) = caller else {
        return Err(ApiError::not_found(
            "this service does not authenticate: it was started with OSS_VERDICT_AUTH=none",
            &rid.0,
        ));
    };
    let ops: Vec<&str> = c.operations.iter().map(|o| o.name()).collect();
    Ok(Json(serde_json::json!({
        "caller_id": c.caller_id,
        "tenant_id": c.tenant_id,
        "allowed_operations": ops,
        "environments": c.environments,
    })))
}

/// The route layer: the caller's credential must allow every operation the
/// route needs (and `verdict:redo` when the run it records redoes a
/// verdict), and every organization the request names (in its path, query
/// or body) must be the credential's, as must the environment of a write it
/// binds. A write's principal is set to the caller's, and its body is passed
/// on as it was checked.
pub async fn authorize(req: Request, next: Next) -> Response {
    let rid = request_id(&req);
    match admit(req, &rid).await {
        Ok((req, freeze)) => {
            let res = next.run(req).await;
            // Contracts keep no principal yet, so who froze one is logged.
            if let (Some(f), StatusCode::ACCEPTED) = (freeze, res.status()) {
                tracing::info!(
                    request_id = %rid,
                    caller = %f.caller,
                    tenant = %f.tenant,
                    project = %f.project,
                    thread = %f.thread,
                    version = %f.version,
                    "contract frozen"
                );
            }
            res
        }
        Err(refused) => refused,
    }
}

/// Who froze what, for the log.
struct Frozen {
    caller: String,
    tenant: String,
    project: String,
    thread: String,
    version: String,
}

async fn admit(req: Request, rid: &str) -> Result<(Request, Option<Frozen>), Response> {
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
    // Any known token may ask who it is.
    if route == "/v1/whoami" {
        return Ok((Request::from_parts(parts, body), None));
    }
    let forbid = |why: String| {
        tracing::warn!(request_id = rid, caller = %caller.caller_id, "refused: {why}");
        ApiError::new(StatusCode::FORBIDDEN, "forbidden", why, rid).into_response()
    };
    let bad = |why: String| ApiError::bad_request(why, rid).into_response();
    let Some(ops) = Operation::of(&parts.method, &route) else {
        return Err(forbid(format!(
            "no operation allows {} {route}",
            parts.method
        )));
    };
    if let Some(op) = ops.iter().find(|op| !caller.operations.contains(op)) {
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
    let mut frozen = None;
    let mut environment = None;
    if parts.method == Method::POST {
        let (_, mut json) = idempotency::json_object(body, rid).await?;
        for k in ["tenant", "tenant_id"] {
            match json.get(k) {
                None => {}
                Some(Value::String(t)) => named.push(t.clone()),
                Some(_) => return Err(bad(format!("`{k}` must be a string"))),
            }
        }
        // Redoing a verdict is its own permission, on top of recording a run.
        let redoes = route == "/v1/runs" && json.get("redo").is_some_and(|r| !r.is_null());
        if redoes && !caller.operations.contains(&Operation::VerdictRedo) {
            return Err(forbid(format!(
                "the token's credential does not allow `{}`, which redoing a verdict needs",
                Operation::VerdictRedo.name()
            )));
        }
        environment = Some(
            json.get("environment_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
        );
        if ops == [Operation::ContractFreeze] {
            let text = |k: &str| match json.get(k) {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => String::new(),
            };
            frozen = Some(Frozen {
                caller: caller.caller_id.clone(),
                tenant: caller.tenant_id.clone(),
                project: text("project"),
                thread: text("thread"),
                version: text("version"),
            });
        } else {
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
    if let Some(other) = named.iter().find(|t| **t != caller.tenant_id) {
        tracing::warn!(request_id = rid, named = %other, "refused: another organization");
        return Err(forbid(format!(
            "this request names organization `{other}`, but the token's credential is for `{}`; \
             name `{}` instead (with oss-verdict, --tenant {} or $OSS_VERDICT_TENANT)",
            caller.tenant_id, caller.tenant_id, caller.tenant_id
        )));
    }
    if let (Some(allowed), Some(env), true) = (
        &caller.environments,
        &environment,
        ops.iter().any(|op| op.per_environment()),
    ) {
        if !env.as_ref().is_some_and(|e| allowed.contains(e)) {
            let list: Vec<String> = allowed.iter().map(|e| format!("`{e}`")).collect();
            let named = match env {
                Some(e) => format!("environment `{e}`"),
                None => "no environment".into(),
            };
            return Err(forbid(format!(
                "the token's credential writes only for {}, and this request names {named}",
                list.join(", ")
            )));
        }
    }
    Ok((Request::from_parts(parts, body), frozen))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "ovt_a-test-token-that-is-long-enough-0001";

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
        let mut bound = entry(
            &sha("ovt_another-token-that-is-long-enough-02"),
            &["verdict:issue"],
        );
        bound["environments"] = serde_json::json!(["ci-gate"]);
        let mut unbound = entry(
            &sha("ovt_a-third-token-that-is-long-enough-03"),
            &["traces:read"],
        );
        unbound["environments"] = Value::Null;
        let c = parse(serde_json::json!([
            entry(&sha(TOKEN), &["read", "evidence:write"]),
            bound,
            unbound
        ]))
        .unwrap();
        assert_eq!(c.len(), 3);
        let caller = c.caller(TOKEN).unwrap();
        assert_eq!(
            (caller.caller_id.as_str(), caller.tenant_id.as_str()),
            ("ci", "acme")
        );
        assert_eq!(
            caller.operations,
            [Operation::Read, Operation::EvidenceWrite]
        );
        assert_eq!(caller.environments, None);
        assert_eq!(caller.credential, sha(TOKEN));
        let bound = c
            .caller("ovt_another-token-that-is-long-enough-02")
            .unwrap();
        assert_eq!(bound.environments, Some(vec!["ci-gate".to_owned()]));
        assert!(c
            .caller("ovt_a-test-token-that-is-long-enough-0002")
            .is_none());
    }

    /// Each problem fails with a message that names it, and never repeats
    /// the token, even when the token is where its hash should be.
    #[test]
    fn every_bad_configuration_fails_and_names_the_problem() {
        let ok = sha(TOKEN);
        let empty = sha("");
        let with_envs = |envs: Value| {
            let mut e = entry(&ok, &["read"]);
            e["environments"] = envs;
            serde_json::json!([e]).to_string()
        };
        let cases: Vec<(String, &str)> =
            vec![
            ("".into(), "must be a JSON array"),
            ("{}".into(), "must be a JSON array"),
            ("[".into(), "must be a JSON array"),
            (
                format!("[{}] x", entry(&ok, &["read"])),
                "must be a JSON array",
            ),
            ("[]".into(), "empty array"),
            ("[1]".into(), "credential 1 is not a JSON object"),
            (
                serde_json::json!([{"caller_id": "ci", "tenant_id": "acme", "token_sha256": ok}])
                    .to_string(),
                "must have the fields",
            ),
            (
                serde_json::json!([{"caller_id": "ci", "tenant_id": "acme", "token_sha256": ok,
                    "allowed_operations": ["read"], "token": TOKEN}])
                .to_string(),
                "must have the fields",
            ),
            (
                serde_json::json!([{"caller_id": "", "tenant_id": "acme", "token_sha256": ok,
                    "allowed_operations": ["read"]}])
                .to_string(),
                "caller_id that is not 1 to 255 bytes",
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
            (with_envs(serde_json::json!([])), "not a non-empty array"),
            (with_envs(serde_json::json!("ci-gate")), "not a non-empty array"),
            (with_envs(serde_json::json!([".."])), "not an environment id"),
            (with_envs(serde_json::json!(["ci", 7])), "not an environment id"),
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
    fn a_token_starts_with_ovt_and_is_32_to_4096_bytes_without_surrounding_whitespace() {
        let body = |n: usize| format!("ovt_{}", "x".repeat(n - 4));
        let cases = [
            (body(31), false),
            (body(32), true),
            (body(4096), true),
            (body(4097), false),
            ("x".repeat(40), false),
            (format!("OVT_{}", "x".repeat(40)), false),
            (format!(" {}", body(40)), false),
            (format!("{} ", body(40)), false),
            (format!("{}\t", body(40)), false),
        ];
        for (token, ok) in cases {
            assert_eq!(token_problem(&token).is_none(), ok, "{token:?}");
        }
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
    fn each_route_needs_its_own_operation() {
        let post = |r| Operation::of(&Method::POST, r);
        let one = |op: &'static Operation| Some(std::slice::from_ref(op));
        assert_eq!(post("/v1/contracts"), one(&Operation::ContractFreeze));
        assert_eq!(post("/v1/attempts"), one(&Operation::AttemptWrite));
        assert_eq!(post("/v1/evidence"), one(&Operation::EvidenceWrite));
        assert_eq!(post("/v1/verdicts"), one(&Operation::VerdictIssue));
        assert_eq!(post("/v1/outcomes"), one(&Operation::OutcomeWrite));
        // No route is for redoing alone: it is asked of a run with a redo.
        assert_eq!(Operation::VerdictRedo.name(), "verdict:redo");
        assert!(Operation::ALL.contains(&Operation::VerdictRedo));
        assert!(Operation::VerdictRedo.per_environment());
        assert_eq!(post("/v1/elsewhere"), None);
        assert_eq!(Operation::of(&Method::PUT, "/v1/contracts"), None);
        // Recording a run writes all three records, so it needs all three.
        assert_eq!(
            post("/v1/runs"),
            Some(
                &[
                    Operation::AttemptWrite,
                    Operation::EvidenceWrite,
                    Operation::VerdictIssue
                ][..]
            )
        );
        let get = |r| Operation::of(&Method::GET, r);
        assert_eq!(get("/v1/evidence"), one(&Operation::Read));
        assert_eq!(get("/v1/evidence/latest"), one(&Operation::Read));
        assert_eq!(get("/v1/traces/status"), one(&Operation::TracesRead));
        assert_eq!(
            get("/v1/traces/threads/{thread_id}"),
            one(&Operation::TracesRead)
        );
    }
}
