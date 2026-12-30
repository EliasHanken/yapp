//! Terminals you watch: asking the server for them, building the screen from the packets
//! that come, and letting go of it the moment it may no longer be seen.
//!
//! A packet counts only from someone the server says shares a terminal, and only while you
//! watch that very share: the media server lets some send for a moment after they stopped.
//! What comes is not trusted ([`View::take`]).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, broadcast, mpsc};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use yapp_domain::{TerminalId, UserId};
use yapp_protocol::http::ErrorCode;
use yapp_protocol::terminal::{FRESH_EVERY_S, WatchTerminalRequest};
use yapp_terminal::wire::{PACKET, PARTS};
use yapp_terminal::{Took, View};

use super::{changed, shared_by};
use crate::api::ApiError;
use crate::client::ClientEvent;
use crate::engine::Shared;

/// Between two requests for a fresh screen: a little more than the server asks for, as two
/// requests don't take the same time to get there.
const AGAIN: Duration = Duration::from_millis(FRESH_EVERY_S * 1000 + 250);
/// How long a screen that was asked for may take before it's asked for again.
const PATIENCE: Duration = Duration::from_secs(5);
/// What a sharer may send, in bytes a second over time, and at once. `yapp-term` keeps to a
/// quarter of the first; the second is two of the largest screens there are.
const RATE: f64 = 256_000.0;
const BURST: f64 = (2 * PARTS * PACKET) as f64;

/// How watching someone's terminal goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalWatch {
    /// Its first screen hasn't come.
    Opening,
    /// The screen is as they see it.
    Live,
    /// Something was lost on the way, or the call's connection was: the screen is from
    /// before that until a fresh one comes.
    CatchingUp,
    /// They don't show it to you.
    Refused,
    /// They sent something that isn't a terminal's screen. Nothing more is taken.
    Unreadable,
}

/// A terminal you watch.
#[derive(Debug)]
struct Watched {
    /// Your stay in which you asked ([`crate::voice::Voices::stay`]): it's over with that.
    stay: u64,
    share: TerminalId,
    state: TerminalWatch,
    view: View,
    /// The app was told of a change and hasn't looked since.
    told: bool,
    allowance: Allowance,
    /// A fresh screen is needed.
    lost: Arc<Notify>,
    /// Ends asking for it.
    end: CancellationToken,
}

impl Watched {
    fn of(share: TerminalId, stay: u64) -> Watched {
        Watched {
            stay,
            share,
            state: TerminalWatch::Opening,
            view: View::default(),
            told: false,
            allowance: Allowance::new(Instant::now()),
            lost: Arc::default(),
            end: CancellationToken::new(),
        }
    }

    /// Nothing more comes, and what was there is gone.
    fn over(&mut self, why: TerminalWatch) {
        self.state = why;
        self.view = View::default();
        self.end.cancel();
    }

    fn is_over(&self) -> bool {
        matches!(
            self.state,
            TerminalWatch::Refused | TerminalWatch::Unreadable
        )
    }
}

/// What someone may still send ([`RATE`], [`BURST`]).
#[derive(Debug)]
struct Allowance {
    bytes: f64,
    at: Instant,
}

impl Allowance {
    fn new(now: Instant) -> Allowance {
        Allowance {
            bytes: BURST,
            at: now,
        }
    }

    /// Whether `bytes` more are within it.
    fn spend(&mut self, bytes: usize, now: Instant) -> bool {
        let earned = now.saturating_duration_since(self.at).as_secs_f64() * RATE;
        self.bytes = (self.bytes + earned).min(BURST) - bytes as f64;
        self.at = now;
        self.bytes >= 0.0
    }
}

#[derive(Debug, Default)]
pub(super) struct Watching {
    all: Mutex<HashMap<UserId, Watched>>,
    /// The call's connection is there. Set and read with `all` locked.
    up: AtomicBool,
    /// Those to begin asking the server for, set when the client runs calls.
    begin: OnceLock<mpsc::UnboundedSender<UserId>>,
}

impl Watching {
    fn lock(&self) -> MutexGuard<'_, HashMap<UserId, Watched>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn users(&self) -> HashSet<UserId> {
        self.lock().keys().copied().collect()
    }

    pub(super) fn state(&self, user: UserId) -> Option<TerminalWatch> {
        self.lock().get(&user).map(|w| w.state)
    }

    pub(super) fn read<R>(&self, user: UserId, read: impl FnOnce(&View) -> R) -> Option<R> {
        let mut all = self.lock();
        let watched = all.get_mut(&user)?;
        watched.told = false;
        Some(read(&watched.view))
    }

    /// Forgets those `keep` says no to, screens and all; returns whose they were.
    fn forget(&self, keep: impl Fn(UserId, &Watched) -> bool) -> Vec<UserId> {
        let mut gone = Vec::new();
        self.lock().retain(|user, watched| {
            let stays = keep(*user, watched);
            if !stays {
                watched.end.cancel();
                gone.push(*user);
            }
            stays
        });
        gone
    }
}

fn forget(sh: &Shared, keep: impl Fn(UserId, &Watched) -> bool) {
    for user_id in sh.calls.terminals.watching.forget(keep) {
        changed(sh, ClientEvent::TerminalScreen { user_id });
    }
}

/// You want to watch what `user` shares now.
pub(super) fn watch(sh: &Shared, user: UserId) {
    let watching = &sh.calls.terminals.watching;
    let stay = sh.voice.stay();
    let (Some(begin), Some(share)) = (watching.begin.get(), shared_by(sh, user)) else {
        return;
    };
    if user == sh.user.id {
        return;
    }
    {
        let mut all = watching.lock();
        if (all.get(&user)).is_some_and(|w| (w.share, w.stay) == (share, stay) && !w.is_over()) {
            return;
        }
        if let Some(before) = all.insert(user, Watched::of(share, stay)) {
            before.end.cancel();
        }
    }
    let _ = begin.send(user);
    changed(sh, ClientEvent::TerminalScreen { user_id: user });
}

pub(super) fn unwatch(sh: &Shared, user: UserId) {
    forget(sh, |whose, _| whose != user);
}

/// The server took you off the share `id`.
pub(crate) fn unwatched(sh: &Shared, id: TerminalId) {
    forget(sh, |_, watched| watched.share != id);
}

/// The call's connection dropped, or there is a new one. What came meanwhile is lost
/// without a trace until the next change, so no screen counts as current from the drop
/// until one came by the new connection.
pub(super) fn connected(sh: &Shared, up: bool) {
    let mut behind = Vec::new();
    {
        let watching = &sh.calls.terminals.watching;
        let mut all = watching.lock();
        watching.up.store(up, Ordering::Relaxed);
        for (user, watched) in all.iter_mut() {
            if watched.state == TerminalWatch::Live {
                watched.state = TerminalWatch::CatchingUp;
                behind.push(*user);
            }
            if up {
                watched.lost.notify_one();
            }
        }
    }
    for user_id in behind {
        changed(sh, ClientEvent::TerminalScreen { user_id });
    }
}

/// Asks the server for each terminal you begin to watch, and forgets those that may no
/// longer be seen.
pub(super) async fn run(sh: Arc<Shared>) {
    let mut wake = sh.events.subscribe();
    let (begin, mut begun) = mpsc::unbounded_channel();
    let _ = sh.calls.terminals.watching.begin.set(begin);
    // Someone's stop reaches the server before the next request for the same person.
    let mut turns: HashMap<UserId, Arc<tokio::sync::Mutex<()>>> = HashMap::new();
    loop {
        tokio::select! {
            _ = sh.calls_end.cancelled() => break,
            Some(user) = begun.recv() => {
                let turn = turns.entry(user).or_default().clone();
                crate::spawning::spawn(keep_asking(sh.clone(), user, turn));
            }
            woke = wake.recv() => match woke {
                Ok(ClientEvent::VoiceChanged | ClientEvent::Connection(_))
                | Err(broadcast::error::RecvError::Lagged(_)) => {
                    let stay = sh.voice.stay();
                    forget(&sh, |user, w| {
                        w.stay == stay && shared_by(&sh, user) == Some(w.share)
                    });
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
    forget(&sh, |_, _| false);
}

/// Has the server list you among those who watch `user`'s terminal, asks for a fresh screen
/// whenever one is needed, and takes you off the list at the end.
async fn keep_asking(sh: Arc<Shared>, user: UserId, turn: Arc<tokio::sync::Mutex<()>>) {
    let _turn = turn.lock().await;
    let watched = |all: MutexGuard<'_, HashMap<UserId, Watched>>| {
        let w = all.get(&user)?;
        Some((w.share, w.lost.clone(), w.end.clone()))
    };
    let Some((share, lost, end)) = watched(sh.calls.terminals.watching.lock()) else {
        return;
    };
    while !end.is_cancelled() {
        let asked = Instant::now();
        let mut again = asked + AGAIN;
        match say(&sh, user, true).await {
            Ok(()) => {}
            Err(ApiError::Status {
                code: ErrorCode::Forbidden,
                ..
            }) => {
                over(&sh, user, share, TerminalWatch::Refused);
                return;
            }
            // Stopped meanwhile; the word on that is on its way.
            Err(ApiError::Status {
                code: ErrorCode::NotFound | ErrorCode::UnknownEndpoint,
                ..
            }) => {
                forget(&sh, |whose, w| whose != user || w.share != share);
                return;
            }
            Err(e) => {
                tracing::warn!(error = %e, "couldn't ask for a terminal's screen");
                if let ApiError::Status {
                    retry_after_s: Some(s),
                    ..
                } = e
                {
                    again = again.max(Instant::now() + Duration::from_secs(s));
                }
                lost.notify_one();
            }
        }
        tokio::select! {
            () = end.cancelled() => break,
            () = needed(&sh, user, &lost) => {}
        }
        tokio::select! {
            () = end.cancelled() => break,
            () = tokio::time::sleep_until(again) => {}
        }
    }
    if shared_by(&sh, user) == Some(share)
        && let Err(e) = say(&sh, user, false).await
    {
        tracing::warn!(error = %e, "couldn't say that a terminal isn't watched any more");
    }
}

/// Tells the server that you watch `user`'s terminal, or no longer do. Whose it is stays out
/// of the address where the server can take it in the body, as a proxy may log addresses.
async fn say(sh: &Shared, user: UserId, watching: bool) -> Result<(), ApiError> {
    let req = WatchTerminalRequest { user_id: user };
    let in_body = sh.server_terminal_watching.load(Ordering::Relaxed);
    match (in_body, watching) {
        (true, true) => sh.api.watch_terminal(&req).await,
        (true, false) => sh.api.unwatch_terminal(&req).await,
        (false, true) => sh.api.watch_terminal_by_address(user).await,
        (false, false) => sh.api.unwatch_terminal_by_address(user).await,
    }
}

/// Returns once `user`'s screen has to be asked for again.
async fn needed(sh: &Shared, user: UserId, lost: &Notify) {
    loop {
        let late = tokio::time::timeout(PATIENCE, lost.notified()).await;
        let live = sh.calls.terminals.watching.state(user) == Some(TerminalWatch::Live);
        if late.is_ok() || !live {
            return;
        }
    }
}

fn over(sh: &Shared, user: UserId, share: TerminalId, why: TerminalWatch) {
    {
        let mut all = sh.calls.terminals.watching.lock();
        let Some(watched) = all.get_mut(&user).filter(|w| w.share == share) else {
            return;
        };
        watched.over(why);
    }
    changed(sh, ClientEvent::TerminalScreen { user_id: user });
}

/// A packet came through the call from `from`, the media server's name for them.
pub(in crate::call) fn received(sh: &Shared, from: &str, packet: &[u8]) {
    let Ok(user) = from.parse::<UserId>() else {
        return;
    };
    let share = shared_by(sh, user);
    let tell = {
        let watching = &sh.calls.terminals.watching;
        let mut all = watching.lock();
        let up = watching.up.load(Ordering::Relaxed);
        let watched = all.get_mut(&user);
        let Some(watched) = watched.filter(|w| Some(w.share) == share && !w.is_over()) else {
            return;
        };
        match watched.allowance.spend(packet.len(), Instant::now()) {
            true => take(watched, packet, up),
            false => watched.over(TerminalWatch::Unreadable),
        }
        !std::mem::replace(&mut watched.told, true)
    };
    if tell {
        changed(sh, ClientEvent::TerminalScreen { user_id: user });
    }
}

/// Some packets still come while the call's connection is gone (not `up`): they are shown,
/// but what follows them may be lost.
fn take(watched: &mut Watched, packet: &[u8], up: bool) {
    match watched.view.take(packet) {
        Took::Current if up => watched.state = TerminalWatch::Live,
        Took::Current => watched.state = TerminalWatch::CatchingUp,
        Took::Waiting => {}
        Took::Gap => {
            watched.state = TerminalWatch::CatchingUp;
            watched.lost.notify_one();
        }
        Took::Bad => {
            tracing::warn!("someone's terminal sent what isn't a screen");
            watched.over(TerminalWatch::Unreadable);
        }
    }
}

#[cfg(feature = "testing")]
pub(super) fn pretend(sh: &Shared, user: UserId, packets: Vec<Vec<u8>>) {
    let share = shared_by(sh, user).unwrap_or_else(TerminalId::new);
    let mut watched = Watched::of(share, sh.voice.stay());
    for packet in packets {
        take(&mut watched, &packet, true);
    }
    sh.calls.terminals.watching.lock().insert(user, watched);
}

#[cfg(feature = "testing")]
pub(super) fn pretend_begins(sh: &Shared) {
    let (begin, _) = mpsc::unbounded_channel();
    let _ = sh.calls.terminals.watching.begin.set(begin);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sharer_may_send_whole_screens_and_a_steady_stream_but_not_a_flood() {
        let start = Instant::now();
        let mut honest = Allowance::new(start);
        assert!(honest.spend(PARTS * PACKET, start), "the largest screen");
        for s in 1..600 {
            let now = start + Duration::from_secs(s);
            assert!(honest.spend(64_000, now), "what yapp-term keeps to, {s} s");
        }
        let mut flood = Allowance::new(start);
        let sent = (1..10_000).take_while(|_| flood.spend(PACKET, start));
        assert_eq!(sent.count(), 2 * PARTS);
    }
}
