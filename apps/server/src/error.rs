use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use yapp_protocol::http::{ErrorBody, ErrorCode, ErrorDetail, RateLimitKind};

/// Errors surfaced to API callers (ADR-0007). `Internal` details are logged, never sent.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("not found")]
    NotFound,
    #[error("unauthorized")]
    Unauthorized,
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("payload too large")]
    PayloadTooLarge,
    /// `limit` says which per-person limit it was; none for signing in.
    #[error("rate limited")]
    RateLimited {
        retry_after_s: u64,
        limit: Option<RateLimitKind>,
    },
    #[error("current password is wrong")]
    WrongPassword,
    #[error("forbidden")]
    Forbidden,
    #[error("invite is invalid, used or expired")]
    InvalidInvite,
    #[error("username is taken")]
    UsernameTaken,
    #[error("a channel with that name exists")]
    NameTaken,
    #[error("this server has no such endpoint")]
    UnknownEndpoint,
    /// A service we rely on failed; the message says which, in plain words.
    #[error("{0}")]
    Unavailable(&'static str),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError::Internal(e.into())
    }
}

impl AppError {
    pub fn code(&self) -> ErrorCode {
        match self {
            AppError::NotFound => ErrorCode::NotFound,
            AppError::Unauthorized => ErrorCode::Unauthorized,
            AppError::InvalidRequest(_) => ErrorCode::InvalidRequest,
            AppError::PayloadTooLarge => ErrorCode::PayloadTooLarge,
            AppError::RateLimited { .. } => ErrorCode::RateLimited,
            AppError::WrongPassword => ErrorCode::WrongPassword,
            AppError::Forbidden => ErrorCode::Forbidden,
            AppError::InvalidInvite => ErrorCode::InvalidInvite,
            AppError::UsernameTaken => ErrorCode::UsernameTaken,
            AppError::NameTaken => ErrorCode::NameTaken,
            AppError::UnknownEndpoint => ErrorCode::UnknownEndpoint,
            AppError::Unavailable(_) => ErrorCode::Unavailable,
            AppError::Internal(_) => ErrorCode::Internal,
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            AppError::NotFound => StatusCode::NOT_FOUND,
            AppError::Unauthorized => StatusCode::UNAUTHORIZED,
            AppError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            AppError::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            AppError::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
            AppError::WrongPassword | AppError::Forbidden => StatusCode::FORBIDDEN,
            AppError::InvalidInvite => StatusCode::BAD_REQUEST,
            AppError::UsernameTaken | AppError::NameTaken => StatusCode::CONFLICT,
            AppError::UnknownEndpoint => StatusCode::NOT_FOUND,
            AppError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            AppError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let message = match &self {
            AppError::Internal(e) => {
                tracing::error!(error = %e, "internal error");
                "internal error".to_owned()
            }
            // The code already says what kind of error it is: the message is the reason.
            AppError::InvalidRequest(why) => why.clone(),
            other => other.to_string(),
        };
        let limit = match &self {
            AppError::RateLimited { limit, .. } => *limit,
            _ => None,
        };
        let body = ErrorBody {
            error: ErrorDetail {
                code: self.code(),
                message,
                limit,
            },
        };
        let mut resp = (self.status(), Json(body)).into_response();
        if let AppError::RateLimited { retry_after_s, .. } = self
            && let Ok(v) = HeaderValue::from_str(&retry_after_s.to_string())
        {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        resp
    }
}
