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
}

pub type Result<T, E = ClientError> = std::result::Result<T, E>;
