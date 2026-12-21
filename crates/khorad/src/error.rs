//! Internal structured error types for `khorad`.
//!
//! Boundary invariant (ADR-002):
//! - Internal Rust layers preserve rich diagnostic context (`context`, `detail`) for structured `tracing`.
//! - HTTP and WebSocket wire responses ALWAYS emit strictly `{ "err_code": <u16> }` with zero prose leaks.

use std::fmt;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use khora_proto::{ErrCode, ErrorBody};

/// Structured internal daemon error that maps cleanly to pure-numeric wire `ErrCode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonError {
    pub code: ErrCode,
    pub context: &'static str,
    pub detail: Option<String>,
}

impl DaemonError {
    #[must_use]
    pub const fn new(code: ErrCode, context: &'static str) -> Self {
        Self {
            code,
            context,
            detail: None,
        }
    }

    #[must_use]
    pub fn with_detail(code: ErrCode, context: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            context,
            detail: Some(detail.into()),
        }
    }
}

impl From<ErrCode> for DaemonError {
    fn from(code: ErrCode) -> Self {
        Self::new(code, "core")
    }
}

impl fmt::Display for DaemonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            Some(detail) => write!(
                f,
                "err_code={} ctx={} detail={detail}",
                self.code, self.context
            ),
            None => write!(f, "err_code={} ctx={}", self.code, self.context),
        }
    }
}

impl std::error::Error for DaemonError {}

/// Maps a canonical `ErrCode` to its HTTP status code.
#[must_use]
pub const fn status_for_err_code(code: ErrCode) -> StatusCode {
    match code {
        ErrCode::AuthInvalid => StatusCode::UNAUTHORIZED,
        ErrCode::ProtoVersionMismatch | ErrCode::InvalidPayload | ErrCode::MetaVersionStale => {
            StatusCode::BAD_REQUEST
        }
        ErrCode::PermissionDenied | ErrCode::MemScopeForbidden => StatusCode::FORBIDDEN,
        ErrCode::TokenBudgetExceeded | ErrCode::MaxTurnsExceeded => StatusCode::TOO_MANY_REQUESTS,
        ErrCode::ApprovalPending => StatusCode::ACCEPTED,
        ErrCode::NodeNotFound
        | ErrCode::SpaceNotFoundOrNotMember
        | ErrCode::MemCardNotFound
        | ErrCode::ExtDocNotFound => StatusCode::NOT_FOUND,
        ErrCode::NodeUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        ErrCode::InternalError => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

impl IntoResponse for DaemonError {
    fn into_response(self) -> Response {
        let code_u16 = self.code as u16;
        let detail = self.detail.as_deref().unwrap_or("");
        if self.code == ErrCode::InternalError {
            tracing::error!(
                err_code = code_u16,
                context = self.context,
                detail,
                "khorad_http_internal_error"
            );
        } else {
            tracing::warn!(
                err_code = code_u16,
                context = self.context,
                detail,
                "khorad_http_error"
            );
        }
        let status = status_for_err_code(self.code);
        (
            status,
            Json(ErrorBody {
                err_code: self.code,
            }),
        )
            .into_response()
    }
}

/// Typed outbound WebSocket transmission error (replaces opaque `()` errors).
#[derive(Debug)]
pub enum WsSendError {
    Serialize(serde_json::Error),
    Transport(axum::Error),
}

impl fmt::Display for WsSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Serialize(err) => write!(f, "ws_serialize_error: {err}"),
            Self::Transport(err) => write!(f, "ws_transport_error: {err}"),
        }
    }
}

impl std::error::Error for WsSendError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Serialize(err) => Some(err),
            Self::Transport(err) => Some(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_error_preserves_internal_context_and_maps_http_status() {
        let err = DaemonError::with_detail(ErrCode::InvalidPayload, "create_space", "bad_json");
        assert_eq!(err.code, ErrCode::InvalidPayload);
        assert_eq!(status_for_err_code(err.code), StatusCode::BAD_REQUEST);
        assert!(err.to_string().contains("ctx=create_space"));
        assert!(err.to_string().contains("detail=bad_json"));

        assert_eq!(
            status_for_err_code(ErrCode::NodeUnavailable),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            status_for_err_code(ErrCode::AuthInvalid),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status_for_err_code(ErrCode::PermissionDenied),
            StatusCode::FORBIDDEN
        );
    }
}
