//! Telling the server that you speak to a bot, so that the others see it (`voice.ask.v1`). One
//! thing at a time and the newest last, so two never pass each other. That you're done is told
//! until it got there: a mark that stays would say something untrue.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use yapp_domain::UserId;
use yapp_protocol::version::VOICE_ASK;

use crate::engine::Shared;

/// The waits before it's tried again. After that, the seat's end takes the mark along.
const AGAIN: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(2),
    Duration::from_secs(5),
];

#[derive(Debug, Default)]
pub(super) struct Telling {
    /// The server knows it, and so does this app.
    pub(super) known: AtomicBool,
    /// The bot you speak to now.
    wanted: Mutex<Option<UserId>>,
    /// Held while the server is told. Whether it may show others that you do.
    turn: tokio::sync::Mutex<bool>,
}

impl Telling {
    fn wanted(&self) -> MutexGuard<'_, Option<UserId>> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// After `ready`: note whether the server knows it, if this app does.
pub(crate) fn known(sh: &Shared, server_has: bool) {
    let may = server_has && sh.api.speaks(VOICE_ASK);
    (sh.calls.asks.telling.known).store(may, Ordering::Relaxed);
}

/// You speak to `to` from now on, or to none any more. Nothing waits for it: on a server that
/// can't be told, or doesn't know this, you ask all the same.
pub(super) fn say(sh: &Arc<Shared>, to: Option<UserId>) {
    let telling = &sh.calls.asks.telling;
    *telling.wanted() = to;
    if telling.known.load(Ordering::Relaxed) {
        crate::spawning::spawn(tell(sh.clone()));
    }
}

async fn tell(sh: Arc<Shared>) {
    let telling = &sh.calls.asks.telling;
    let mut may_show = telling.turn.lock().await;
    let wanted = *telling.wanted();
    if let Some(to) = wanted {
        *may_show = true;
        if let Err(e) = sh.api.ask_aloud(to).await {
            tracing::debug!(error = %e, "the others don't see that you ask a bot");
        }
        return;
    }
    for wait in AGAIN {
        if !*may_show || telling.wanted().is_some() {
            return;
        }
        match sh.api.end_asking().await {
            Ok(()) => *may_show = false,
            Err(e) => {
                tracing::debug!(error = %e, "the others may still see that you ask a bot");
                tokio::time::sleep(wait).await;
            }
        }
    }
}
