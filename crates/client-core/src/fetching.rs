//! Lists fetched from the server on each connection, and tried again until held: what a
//! list says is wrong until then, and nothing else would ask for it before the next
//! connection.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::client::ConnectionState;
use crate::engine::Shared;
use crate::error::Result;

const FIRST_RETRY: Duration = Duration::from_millis(500);
const LAST_RETRY: Duration = Duration::from_secs(60);

/// Run `fetch` in the background, again after a while each time it fails (longer after
/// each), until it succeeds or the connection is lost: the next one starts its own.
pub(crate) fn fetch_until_held<F>(
    sh: &Arc<Shared>,
    what: &'static str,
    fetch: impl Fn(Arc<Shared>) -> F + Send + 'static,
) where
    F: Future<Output = Result<()>> + Send + 'static,
{
    keep_at(sh, what, Box::new(move |sh| Box::pin(fetch(sh))));
}

type Fetching = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

/// [`fetch_until_held`], once for all that's fetched.
fn keep_at(
    sh: &Arc<Shared>,
    what: &'static str,
    fetch: Box<dyn Fn(Arc<Shared>) -> Fetching + Send>,
) {
    let sh = sh.clone();
    let mut state = sh.state.subscribe();
    crate::spawning::spawn(async move {
        let mut wait = FIRST_RETRY;
        while let Err(e) = fetch(sh.clone()).await {
            tracing::debug!(error = %e, what, "fetching failed; will retry");
            // Some are fetched as the connection starts, before it's called online.
            let lost = async {
                let connected =
                    |s: &_| matches!(s, ConnectionState::Connecting | ConnectionState::Online);
                let _ = state.wait_for(|s| !connected(s)).await;
            };
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = lost => return,
                () = sh.cancel.cancelled() => return,
            }
            wait = (wait * 2).min(LAST_RETRY);
        }
    });
}
