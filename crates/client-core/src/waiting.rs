//! Small changes wait for a connection (#1249): what you change is kept first
//! ([`crate::cache`]'s `waiting`), shows from then on, and goes to the server from there, now or
//! when there's a connection again. So there's one way for both, and a restart in between loses
//! nothing.
//!
//! The server decides when it arrives, as always. If it says no, what you changed goes back, and
//! you hear why.
//!
//! Each arrives once: an answer that's lost has it asked again, so only what can be said twice
//! and still be so once may wait here, such as "my 👍 is on this".

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Notify, oneshot, watch};
use yapp_domain::{ChannelId, MessageId, ReactionEmoji};

use crate::api::ApiError;
use crate::cache::{Waiting, Wanted};
use crate::client::{ClientEvent, ClientHandle, ConnectionState};
use crate::engine::{Shared, now_ms, send_backoff_ms};
use crate::error::{ClientError, Result};

#[cfg(test)]
mod tests;

/// The channel it changed something in, and where it hears of it.
type Asker = (ChannelId, oneshot::Sender<Result<()>>);

#[derive(Default)]
pub(crate) struct Waits {
    /// Something waits, or may go now.
    pub(crate) wake: Notify,
    /// Who changed it and is still there to hear what the server says, by its turn, and in which
    /// channel. Held while one is kept, so that no answer comes before whoever asked is in here.
    asked: tokio::sync::Mutex<HashMap<i64, Asker>>,
}

impl ClientHandle {
    /// Add (`on`) or remove your reaction on a message. It shows here from this call on, before
    /// what it returns is awaited, and waits if there's no connection; others see it live once
    /// the server has it. Changed again meanwhile, the newest is what counts.
    ///
    /// What it returns is over when the server took it or refused it, or once it waits for a
    /// connection. Refused, it goes back and the error says why; refused after it waited,
    /// [`ClientEvent::ReactionRefused`] does.
    pub fn react(
        &self,
        channel: ChannelId,
        message: MessageId,
        emoji: &ReactionEmoji,
        on: bool,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let (sh, look) = (self.shared.clone(), self.shared.clone());
        let emoji = emoji.clone();
        let allowed = self.ensure_not_trying_out();
        let change = sh.cache.over().reactions.change(
            (message, emoji.clone()),
            allowed.is_ok().then_some(on),
            move || look.messages_changed(channel),
        );
        let wanted = Wanted::Reaction { message, emoji, on };
        async move {
            allowed?;
            let mut told = None;
            let keep = async {
                let mut asked = sh.waits.asked.lock().await;
                let (turn, before) = sh.cache.keep_change(channel, wanted, now_ms()).await?;
                // Whoever asked for that wants something else by now.
                before.and_then(|before| asked.remove(&before));
                let (tell, hears) = oneshot::channel();
                asked.insert(turn, (channel, tell));
                told = Some(hears);
                Ok(())
            };
            change.settle(keep).await?;
            sh.waits.wake.notify_one();
            let Some(mut told) = told else {
                return Ok(());
            };
            // Nothing runs for such a client. An app's tests may pretend that it's connected:
            // then it's sent from here. Otherwise it's only kept.
            if sh.offline {
                if *sh.state.borrow() == ConnectionState::Online {
                    for waiting in sh.cache.next_changes(now_ms())?.due {
                        let _ = send(&sh, waiting).await;
                    }
                }
                return told.try_recv().unwrap_or(Ok(()));
            }
            tokio::select! {
                // Nobody tells any more once it waits.
                answer = told => answer.unwrap_or(Ok(())),
                () = sh.cancel.cancelled() => Ok(()),
            }
        }
    }

    /// How many of your changes wait for the server.
    pub fn changes_waiting(&self) -> Result<u32> {
        self.shared.cache.changes_waiting()
    }
}

/// Sends what waits, in each channel one after the other.
pub(crate) async fn send_loop(sh: Arc<Shared>) {
    let mut state = sh.state.subscribe();
    // How many times in a row an answer couldn't be written down.
    let mut unwritten = 0;
    loop {
        if sh.auth_expired() {
            // It stays; a new login will deliver it.
            sh.cancel.cancelled().await;
            return;
        }
        // While you try out a role it goes on waiting; stopping wakes this.
        let trying_out = sh.api.trying_out().is_on();
        let next = match sh.cache.next_changes(now_ms()) {
            _ if trying_out => Default::default(),
            Ok(next) => next,
            Err(ClientError::Closed) => return,
            Err(e) => {
                tracing::warn!(error = %e, "reading the changes that wait failed");
                Default::default()
            }
        };
        if !next.later.is_empty() {
            // Nobody stays to hear of what waits for longer.
            let mut asked = sh.waits.asked.lock().await;
            asked.retain(|_, (channel, _)| !next.later.contains(channel));
        }
        if !next.due.is_empty() {
            let sends = next.due.into_iter().map(|waiting| send(&sh, waiting));
            let answers = tokio::select! {
                answers = futures_util::future::join_all(sends) => answers,
                () = sh.cancel.cancelled() => return,
            };
            // The disk still says that it's due now, and it would be asked again at once.
            let Some(told) = answers.into_iter().filter_map(Result::err).max() else {
                unwritten = 0;
                continue;
            };
            let wait = told.max(send_backoff_ms(unwritten));
            unwritten += 1;
            if !pause(&sh, &mut state, wait, told > 0).await {
                return;
            }
            continue;
        }
        let wait = next.then_ms.map_or(Duration::from_secs(60), |then| {
            Duration::from_millis(u64::try_from(then - now_ms()).unwrap_or(0).max(10))
        });
        tokio::select! {
            () = sh.waits.wake.notified() => {}
            () = tokio::time::sleep(wait) => {}
            r = state.changed() => if r.is_err() { return },
            () = sh.cancel.cancelled() => return,
        }
    }
}

/// Nothing is sent for `wait_ms`, as what the server said can't be written down. A change or a
/// connection meanwhile may have it tried once more, unless the server `told` us to wait. Whether
/// to go on after it.
async fn pause(
    sh: &Shared,
    state: &mut watch::Receiver<ConnectionState>,
    wait_ms: i64,
    told: bool,
) -> bool {
    let over = tokio::time::sleep(Duration::from_millis(u64::try_from(wait_ms).unwrap_or(0)));
    tokio::pin!(over);
    loop {
        // Nobody stays to hear of it.
        sh.waits.asked.lock().await.clear();
        tokio::select! {
            () = &mut over => return true,
            () = sh.waits.wake.notified() => {}
            r = state.changed() => if r.is_err() { return false },
            () = sh.cancel.cancelled() => return false,
        }
        if !told {
            return true;
        }
    }
}

/// Ask the server for `waiting`, and keep what became of it. If that can't be written down, the
/// error is how many milliseconds the server told us to wait, or 0.
async fn send(sh: &Shared, waiting: Waiting) -> std::result::Result<(), i64> {
    let mut told = 0;
    let (turn, channel) = (waiting.turn, waiting.channel);
    let Wanted::Reaction { message, emoji, on } = &waiting.wanted;
    let answer = sh.api.react(channel, *message, emoji, *on).await;
    let asks = (sh.waits.asked.lock().await.remove(&turn)).map(|(_, asks)| asks);
    let stored = match answer {
        Ok(now) => {
            let taken = (sh.cache).reaction_taken(turn, *message, now.rev, now.reactions);
            let taken = taken.await;
            sh.messages_changed(channel);
            if let Some(asks) = asks {
                let _ = asks.send(Ok(()));
            }
            taken
        }
        Err(ApiError::Status { status: 401, .. }) => {
            sh.set_state(ConnectionState::AuthExpired);
            Ok(())
        }
        Err(ApiError::Status {
            status: 429,
            retry_after_s,
            ..
        }) => {
            let wait = i64::try_from(retry_after_s.unwrap_or(1)).unwrap_or(60);
            told = wait.saturating_mul(1000);
            let at = now_ms().saturating_add(told);
            sh.cache.put_off_change(turn, at, true).await
        }
        // 408 is a request that took too long on the way, not a no.
        Err(e) if e.is_refusal() && !matches!(e, ApiError::Status { status: 408, .. }) => {
            let refused = sh.cache.change_refused(turn).await;
            sh.messages_changed(channel);
            if matches!(refused, Ok(true)) {
                // Gone meanwhile, with all that was on it: there's nothing left to go back.
                let gone = matches!(e, ApiError::Status { status: 404, .. });
                let why = ClientError::from(e);
                match asks {
                    Some(asks) => drop(asks.send(Err(why))),
                    None if gone => tracing::debug!("a reaction waited for a message that's gone"),
                    None => drop(sh.events.send(ClientEvent::ReactionRefused {
                        channel_id: channel,
                        emoji: emoji.clone(),
                        on: *on,
                        why: why.to_string(),
                    })),
                }
            }
            refused.map(drop)
        }
        Err(e) => {
            tracing::debug!(error = %e, attempts = waiting.attempts, "a change waits on");
            let at = now_ms() + send_backoff_ms(waiting.attempts);
            sh.cache.put_off_change(turn, at, false).await
        }
    };
    stored.map_err(|e| {
        tracing::warn!(error = %e, "keeping what became of a change failed");
        told
    })
}
