//! One attempt at signing in while it's on its way: which server it went to, and what
//! becomes of it when the person goes on to another server or form meanwhile. Its answer
//! is nobody's then.

use gpui::Context;
use tokio::runtime::Handle;
use tokio::task::AbortHandle;
use url::Url;

use super::{Done, SignIn};
use crate::job::Jobs;

/// Dropped, it's stopped.
pub(super) struct Attempt {
    server: Url,
    job: AbortHandle,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.job.abort();
    }
}

impl SignIn {
    /// `job` is on its way to `server`.
    pub(super) fn sent(&mut self, server: Url, job: AbortHandle) {
        self.busy = true;
        self.attempt = Some(Attempt { server, job });
    }

    /// It came back: from which server.
    pub(super) fn answered(&mut self) -> Option<Url> {
        self.busy = false;
        self.attempt.take().map(|attempt| attempt.server.clone())
    }

    /// Stop the one on its way, if any. A late answer finds nobody waiting.
    pub(super) fn give_up(&mut self) {
        if self.attempt.take().is_some() {
            self._task = None;
            self.busy = false;
        }
    }

    /// The field names another server than the one asked: the person has moved on.
    pub(super) fn give_up_elsewhere(&mut self, cx: &mut Context<Self>) {
        let there = self.attempt.as_ref().map(|attempt| &attempt.server);
        if there.is_some() && there != self.server_typed(cx).ok().as_ref() {
            self.give_up();
            cx.notify();
        }
    }
}

/// A client that nobody has taken yet. Given up just as it came back, its sign-in is taken
/// back: it would go on syncing out of sight, and the next start would open it.
pub(super) struct Unclaimed {
    done: Option<Done>,
    rt: Jobs,
}

impl Unclaimed {
    /// Made on the runtime its client works on.
    pub(super) fn new(done: Done) -> Unclaimed {
        Unclaimed {
            done: Some(done),
            rt: Jobs::on(&Handle::current()),
        }
    }

    pub(super) fn take(mut self) -> Done {
        self.done.take().expect("taken once, by value")
    }
}

impl Drop for Unclaimed {
    fn drop(&mut self) {
        if let Some(done) = self.done.take() {
            let client = done.client().clone();
            self.rt.spawn(async move {
                if let Err(e) = client.undo_sign_in().await {
                    log::warn!("couldn't take back a sign-in nobody waited for: {e}");
                }
            });
        }
    }
}
