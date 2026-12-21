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

    /// The value, once loaded.
    pub fn loaded(&self) -> Option<&T> {
        match self {
            Remote::Loaded(v) => Some(v),
            _ => None,
        }
    }

    /// A load that ended without an answer (`why`): `Loading` becomes `Failed`, so a
    /// page doesn't wait forever. Loaded or failed values are left alone.
    pub fn fail_if_loading(&mut self, why: &str) {
        if matches!(self, Remote::Loading) {
            *self = Remote::Failed(why.to_owned());
        }
    }

    /// Start over after a failed load: back to `Loading`, and `true` so the caller
    /// fetches again. A load that is running or done is left alone (`false`).
    pub fn retry(&mut self) -> bool {
        if matches!(self, Remote::Failed(_)) {
            *self = Remote::Loading;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_load_goes_back_to_loading_when_retried() {
        let mut r: Remote<u32> = Remote::Failed("Can't reach the server.".into());
        assert!(r.retry());
        assert!(matches!(r, Remote::Loading));
    }

    #[test]
    fn a_load_that_is_running_or_done_is_not_retried() {
        let mut loading: Remote<u32> = Remote::Loading;
        assert!(!loading.retry());
        assert!(matches!(loading, Remote::Loading));
        let mut loaded = Remote::Loaded(7);
        assert!(!loaded.retry());
        assert!(matches!(loaded, Remote::Loaded(7)));
    }
}
