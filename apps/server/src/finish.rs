//! Changes with something to do once they're saved: closing connections, holding people
//! to it in the call they're in. A request can end in between (its connection closes, or
//! it takes too long), and with it whatever its handler was still to do.

use anyhow::Context as _;
use tracing::Instrument as _;

use crate::error::AppError;

/// Do `work` to its end, whether or not whoever asked for it still waits.
pub async fn to_the_end<T: Send + 'static>(
    work: impl Future<Output = Result<T, AppError>> + Send + 'static,
) -> Result<T, AppError> {
    // In the request's span still, for what it logs.
    let done = tokio::spawn(work.in_current_span()).await;
    done.context("a change stopped midway")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_request_given_up_on_doesnt_stop_what_it_began() {
        let (saved, is_saved) = tokio::sync::oneshot::channel();
        let (go_on, may_go_on) = tokio::sync::oneshot::channel::<()>();
        let (told, is_told) = tokio::sync::oneshot::channel();
        let request = tokio::spawn(to_the_end(async move {
            saved.send(()).unwrap();
            may_go_on.await.unwrap();
            told.send(()).unwrap();
            Ok(())
        }));
        is_saved.await.unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        go_on.send(()).unwrap();
        is_told.await.expect("told all the same");
    }
}
