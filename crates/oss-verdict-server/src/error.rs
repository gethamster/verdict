//! Error envelope: `{"error":{"code","message","request_id"}}`.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use oss_verdict_store::StoreError;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Envelope {
    pub error: ErrorBody,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: &'static str,
    pub message: String,
    pub request_id: String,
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub request_id: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, msg: impl Into<String>, rid: &str) -> Self {
        Self {
            status,
            code,
            message: msg.into(),
            request_id: rid.to_owned(),
        }
    }
    pub fn not_implemented(what: &str, rid: &str) -> Self {
        Self::new(
            StatusCode::NOT_IMPLEMENTED,
            "not_implemented",
            format!("{what} is not implemented yet"),
            rid,
        )
    }
    pub fn store_unavailable(rid: &str) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store is unavailable",
            rid,
        )
    }
    pub fn conflict(msg: impl Into<String>, rid: &str) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", msg, rid)
    }
    pub fn not_found(msg: impl Into<String>, rid: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", msg, rid)
    }
    pub fn bad_request(msg: impl Into<String>, rid: &str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", msg, rid)
    }
    /// Data the service wrote itself could not be read back: a server fault,
    /// never the caller's. Logged with the request id.
    pub fn corrupt(what: &str, err: impl std::fmt::Display, rid: &str) -> Self {
        tracing::error!(request_id = rid, "{what} unreadable: {err}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
            rid,
        )
    }
    /// Map a store error to the wire envelope: an outage is 503, an integrity
    /// conflict is 409, an unimplemented path is 501.
    pub fn from_store(e: StoreError, rid: &str) -> Self {
        match e {
            StoreError::Unavailable(_) => Self::store_unavailable(rid),
            StoreError::Conflict(m) => Self::conflict(m, rid),
            StoreError::NotImplemented(w) => Self::not_implemented(w, rid),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Envelope {
            error: ErrorBody {
                code: self.code,
                message: self.message,
                request_id: self.request_id,
            },
        };
        (self.status, Json(body)).into_response()
    }
}
