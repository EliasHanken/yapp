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

/// Something the server has that may have been seen before (#835): what was seen shows at
/// once, and an answer that fails leaves it. It's to look at: whatever lets someone act goes
/// by the server's own answer, kept elsewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Known<T> {
    /// Never seen, and on its way: that's not the same as none.
    Unknown,
    /// As it was last seen; the newest is on its way, or couldn't be had.
    Seen(T),
    /// As the server just said.
    Here(T),
    /// Never seen, and why it couldn't be had.
    Failed(String),
}

impl<T> Known<T> {
    /// What to begin with, from what was `seen` before.
    pub fn from_seen(seen: Option<T>) -> Known<T> {
        seen.map_or(Known::Unknown, Known::Seen)
    }

    /// What to draw, if anything.
    pub fn value(&self) -> Option<&T> {
        match self {
            Known::Seen(value) | Known::Here(value) => Some(value),
            Known::Unknown | Known::Failed(_) => None,
        }
    }

    pub fn map<U>(&self, f: impl FnOnce(&T) -> U) -> Known<U> {
        match self {
            Known::Unknown => Known::Unknown,
            Known::Seen(value) => Known::Seen(f(value)),
            Known::Here(value) => Known::Here(f(value)),
            Known::Failed(why) => Known::Failed(why.clone()),
        }
    }

    /// It may have changed since: what's here is from before.
    pub fn may_be_old(&mut self) {
        *self = match std::mem::replace(self, Known::Unknown) {
            Known::Here(value) => Known::Seen(value),
            other => other,
        };
    }

    /// The server's `answer`. No answer leaves what's there, as seen before, unless it's
    /// that there's nothing for you to see any more. Whoever draws it says that it couldn't
    /// be refreshed.
    pub fn answered(&mut self, answer: Result<T, ClientError>) {
        match answer {
            Ok(value) => *self = Known::Here(value),
            Err(e) if self.value().is_some() && !matches!(e, ClientError::NotFound) => {
                log::warn!("asking again for what's shown: {e}");
                self.may_be_old();
            }
            Err(e) => *self = Known::Failed(errors::user_message(&e, "the server")),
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

    #[test]
    fn what_was_seen_stays_when_no_answer_comes() {
        let offline = || Err(ClientError::Network("offline".into()));
        let after = |mut known: Known<u32>, answer| {
            known.answered(answer);
            known
        };
        assert_eq!(after(Known::Seen(7), offline()), Known::Seen(7));
        assert_eq!(
            after(Known::Here(7), offline()),
            Known::Seen(7),
            "from before now"
        );
        assert_eq!(after(Known::Seen(7), Ok(8)), Known::Here(8));
        let failed = |known: Known<u32>| matches!(known, Known::Failed(_));
        assert!(failed(after(Known::Unknown, offline())));
        assert!(failed(after(Known::Seen(7), Err(ClientError::NotFound))));
    }
}
