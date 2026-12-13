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
    #[error("wrong username or password")]
    InvalidCredentials,
    #[error("too many attempts; retry in {retry_after_s} s")]
    RateLimited { retry_after_s: u64 },
    #[error("invalid message: {0}")]
    InvalidMessage(String),
    #[error("{0}")]
    Network(String),
    #[error("server error: {0}")]
    Server(String),
}

impl From<crate::api::ApiError> for ClientError {
    fn from(e: crate::api::ApiError) -> Self {
        match e {
            crate::api::ApiError::Transport(t) => ClientError::Network(t),
            other => ClientError::Server(other.to_string()),
        }
    }
}

pub type Result<T, E = ClientError> = std::result::Result<T, E>;
