/// Errors from the client core.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("local cache error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("the client has shut down")]
    Closed,
    #[error("unknown channel")]
    UnknownChannel,
    #[error("local cache has incompatible schema version {version}")]
    IncompatibleCache { version: i64 },
    #[error("corrupt local data: {0}")]
    Corrupt(String),
    #[error("unsupported server address: {0}")]
    UnsupportedOrigin(String),
    #[error("TLS couldn't be set up: {0}")]
    Tls(String),
    #[error("wrong username or password")]
    InvalidCredentials,
    #[error("the current password is wrong")]
    WrongPassword,
    #[error("this invite can't be used: it is unknown, used up, revoked or expired")]
    InvalidInvite,
    /// What was given isn't an invite link or code at all, so it never reached the server.
    #[error("that isn't an invite link or code")]
    NotAnInvite,
    #[error("that username is taken")]
    UsernameTaken,
    #[error("{0}")]
    InvalidAccount(String),
    #[error("you are not allowed to do that")]
    Forbidden,
    #[error("that no longer exists, or you are no longer a member")]
    NotFound,
    #[error("a channel with that name already exists")]
    NameTaken,
    #[error("{0}")]
    InvalidName(String),
    #[error("the server doesn't support this; it may be older than this app")]
    ServerOutdated,
    #[error("{0}")]
    InvalidPassword(String),
    /// `limit` says which limit was reached, when the server said.
    #[error("too many attempts; retry in {retry_after_s} s")]
    RateLimited {
        retry_after_s: u64,
        limit: Option<yapp_protocol::http::RateLimitKind>,
    },
    #[error("invalid message: {0}")]
    InvalidMessage(String),
    #[error("{0}")]
    InvalidProfile(String),
    #[error("that file is larger than the server accepts")]
    FileTooLarge,
    #[error("keychain error: {0}")]
    Keychain(String),
    #[error("{0}")]
    Network(String),
    /// The server understood the request and won't do it; the reason is for people.
    #[error("{0}")]
    Refused(String),
    #[error("server error: {0}")]
    Server(String),
}

impl From<crate::api::ApiError> for ClientError {
    fn from(e: crate::api::ApiError) -> Self {
        use crate::api::ApiError;
        use yapp_protocol::http::ErrorCode;
        match e {
            ApiError::Transport(t) => ClientError::Network(t),
            ApiError::Status {
                code: ErrorCode::Forbidden,
                ..
            } => ClientError::Forbidden,
            ApiError::Status {
                code: ErrorCode::NotFound,
                ..
            } => ClientError::NotFound,
            ApiError::Status {
                code: ErrorCode::NameTaken,
                ..
            } => ClientError::NameTaken,
            ApiError::Status {
                code: ErrorCode::InvalidRequest | ErrorCode::PollClosed | ErrorCode::PollLocked,
                message,
                ..
            } => ClientError::Refused(message),
            ApiError::Status {
                code: ErrorCode::InvalidInvite,
                ..
            } => ClientError::InvalidInvite,
            ApiError::Status {
                code: ErrorCode::PayloadTooLarge,
                ..
            } => ClientError::FileTooLarge,
            // An endpoint the server lacks, or a method it doesn't take there (405 has no
            // JSON body): the server predates this client.
            ApiError::Status {
                code: ErrorCode::UnknownEndpoint,
                ..
            }
            | ApiError::Status { status: 405, .. } => ClientError::ServerOutdated,
            ApiError::Status {
                code: ErrorCode::RateLimited,
                retry_after_s,
                limit,
                ..
            } => ClientError::RateLimited {
                retry_after_s: retry_after_s.unwrap_or(60).min(MAX_RETRY_AFTER_S),
                limit,
            },
            other => ClientError::Server(other.to_string()),
        }
    }
}

/// The longest wait a server may ask for: a day. A larger `Retry-After` is a bug or
/// hostile, and must not overflow a clock.
pub const MAX_RETRY_AFTER_S: u64 = 24 * 60 * 60;

pub type Result<T, E = ClientError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiError;
    use yapp_protocol::http::{ErrorCode, RateLimitKind};

    fn limited(retry_after_s: Option<u64>, limit: Option<RateLimitKind>) -> ApiError {
        ApiError::Status {
            status: 429,
            code: ErrorCode::RateLimited,
            message: "rate limited".into(),
            retry_after_s,
            limit,
        }
    }

    #[test]
    fn a_rate_limit_says_which_limit_and_how_long() {
        let e = ClientError::from(limited(Some(231), Some(RateLimitKind::Calls)));
        assert!(matches!(
            e,
            ClientError::RateLimited {
                retry_after_s: 231,
                limit: Some(RateLimitKind::Calls)
            }
        ));
    }

    #[test]
    fn a_servers_wait_is_held_to_a_day() {
        let e = ClientError::from(limited(Some(u64::MAX), None));
        assert!(matches!(
            e,
            ClientError::RateLimited {
                retry_after_s: 86_400,
                ..
            }
        ));
    }

    #[test]
    fn a_rate_limit_without_details_waits_a_minute_for_something_unnamed() {
        let e = ClientError::from(limited(None, None));
        assert!(matches!(
            e,
            ClientError::RateLimited {
                retry_after_s: 60,
                limit: None
            }
        ));
    }
}
