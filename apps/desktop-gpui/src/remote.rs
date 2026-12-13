//! Something fetched from the server for a panel or dialog.

use yapp_client_core::ClientError;

use crate::errors;

pub enum Remote<T> {
    Loading,
    Loaded(T),
    Failed(String),
}

impl<T> Remote<T> {
    /// The outcome of a client call run on the tokio runtime.
    pub fn from_result(r: Result<Result<T, ClientError>, tokio::task::JoinError>) -> Self {
        match r {
            Ok(Ok(v)) => Remote::Loaded(v),
            Ok(Err(e)) => Remote::Failed(errors::user_message(&e, "the server")),
            Err(e) => Remote::Failed(e.to_string()),
        }
    }
}
