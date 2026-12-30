//! What you're doing, for your friends, and what they are (`doing.v1`,
//! docs/plans/2026-12-30-playing.md), such as "Playing Hades II". Held in memory only, and
//! never logged.
//!
//! The app says what you do with [`ClientHandle::set_doing`]; from there on this keeps the
//! server to it. It goes out while you're connected and friends see you as online or idle,
//! again after each reconnect, and never to a server that doesn't have it. On Do Not Disturb,
//! as invisible, or once you do nothing any more, the server is told that it's over. One
//! request at a time, so the last word said is the last one heard.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::Method;
use tokio::sync::Notify;
use tokio::time::Instant;
use yapp_domain::{DoingName, Known, UserId};
use yapp_protocol::doing::{DoingDto, DoingKind, FriendDoing, SetDoingRequest};

use crate::api::ApiError;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// How long to wait after a failure, at first and at most.
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(60);

/// What someone does. The name is by the rules, whoever sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doing {
    pub kind: DoingKind,
    pub name: DoingName,
}

impl Doing {
    /// What the server said, if this app can show it: a kind it knows, with a name by the
    /// rules.
    fn read(doing: DoingDto) -> Option<Self> {
        let name = DoingName::parse(&doing.name).ok()?;
        (doing.kind.is_known()).then_some(Self {
            kind: doing.kind,
            name,
        })
    }

    fn sent(&self) -> DoingDto {
        DoingDto {
            kind: self.kind,
            name: self.name.as_str().to_owned(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Doings {
    /// The server has it, as it said on connecting last.
    server: AtomicBool,
    known: Mutex<State>,
    /// What's to be said may have changed.
    changed: Notify,
}

#[derive(Default)]
struct State {
    friends: HashMap<UserId, Doing>,
    /// What the app says you do, whether friends may see it now or not.
    mine: Option<Doing>,
    /// What the server holds of this device.
    held: Held,
    /// Counts up whenever the server may have forgotten what it held: what's still under way
    /// then may come to nothing.
    turn: u64,
    /// Connected to a server that has it.
    connected: bool,
    /// Friends may see it, by the status you chose.
    shows: bool,
    /// A task is at it.
    saying: bool,
}

#[derive(Default, Clone, PartialEq, Eq)]
enum Held {
    #[default]
    Nothing,
    This(Doing),
    /// It isn't sure: a request failed, or was overtaken.
    Unsure,
}

impl State {
    /// What friends are to see now.
    fn wanted(&self) -> Option<&Doing> {
        self.mine.as_ref().filter(|_| self.connected && self.shows)
    }

    /// What's to be said next, if anything.
    fn next(&self) -> Option<Option<Doing>> {
        let wanted = self.wanted();
        let said = match &self.held {
            Held::Nothing => wanted.is_none(),
            Held::This(held) => wanted == Some(held),
            Held::Unsure => false,
        };
        (!said).then(|| wanted.cloned())
    }

    /// The server may have forgotten what it held.
    fn unsure(&mut self) {
        self.turn += 1;
        if self.held != Held::Nothing {
            self.held = Held::Unsure;
        }
    }
}

impl Doings {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Connected (`ready`), to a server that has it or not. It holds nothing of this device yet.
pub(crate) fn connected(sh: &Arc<Shared>, server: bool) {
    sh.doings.server.store(server, Ordering::Relaxed);
    {
        let mut state = sh.doings.lock();
        state.turn += 1;
        state.held = Held::Nothing;
        state.connected = server;
    }
    presence_chosen(sh);
}

/// Disconnected: what friends do isn't known any more, and the server forgets what you do.
pub(crate) fn disconnected(sh: &Shared) {
    let had = {
        let mut state = sh.doings.lock();
        state.connected = false;
        state.unsure();
        !std::mem::take(&mut state.friends).is_empty()
    };
    if had {
        let _ = sh.events.send(ClientEvent::DoingChanged);
    }
}

/// You chose a status, here or on another device. The server ended what you did with one that
/// hides it, however short that was.
pub(crate) fn presence_chosen(sh: &Arc<Shared>) {
    let shows = sh.presence.mine().shown(true).shows_doing();
    {
        let mut state = sh.doings.lock();
        state.shows = shows;
        if !shows {
            state.unsure();
        }
    }
    say(sh);
}

/// `friend.doing`.
pub(crate) fn received(sh: &Shared, now: FriendDoing) {
    let doing = now.doing.and_then(Doing::read);
    let changed = {
        let mut state = sh.doings.lock();
        let before = match doing.clone() {
            Some(doing) => state.friends.insert(now.user_id, doing),
            None => state.friends.remove(&now.user_id),
        };
        before != doing
    };
    if changed {
        let _ = sh.events.send(ClientEvent::DoingChanged);
    }
}

/// See to it that the server holds what it should.
fn say(sh: &Arc<Shared>) {
    let begins = {
        let mut state = sh.doings.lock();
        let begins = !state.saying && state.next().is_some();
        state.saying |= begins;
        begins
    };
    sh.doings.changed.notify_one();
    if begins {
        crate::spawning::spawn(say_until_said(sh.clone()));
    }
}

async fn say_until_said(sh: Arc<Shared>) {
    let mut wait = FIRST_RETRY;
    loop {
        let (next, turn) = {
            let mut state = sh.doings.lock();
            let Some(next) = state.next() else {
                state.saying = false;
                return;
            };
            (next, state.turn)
        };
        let req = SetDoingRequest {
            doing: next.as_ref().map(Doing::sent),
        };
        let sent = tokio::select! {
            sent = sh.api.send_json(Method::PUT, "/v1/account/doing", &req) => sent,
            () = sh.cancel.cancelled() => return,
        };
        let pause = {
            let mut state = sh.doings.lock();
            match sent {
                Ok(_) => {
                    wait = FIRST_RETRY;
                    state.held = match next {
                        _ if turn != state.turn => Held::Unsure,
                        Some(doing) => Held::This(doing),
                        None => Held::Nothing,
                    };
                    None
                }
                Err(e) => {
                    state.held = Held::Unsure;
                    // The error may quote what was sent, so only its kind is logged.
                    let limited = match &e {
                        ApiError::Status {
                            status: 429,
                            retry_after_s,
                            ..
                        } => Some(Duration::from_secs(retry_after_s.unwrap_or(1).max(1))),
                        _ => None,
                    };
                    tracing::debug!(
                        refused = e.is_refusal(),
                        limited = limited.is_some(),
                        "saying what you do failed"
                    );
                    if wont_be_taken(&e, next.is_none()) {
                        // It won't be taken the next time either.
                        match next {
                            None => state.held = Held::Nothing,
                            Some(doing) if state.mine.as_ref() == Some(&doing) => state.mine = None,
                            Some(_) => {}
                        }
                        None
                    } else if !state.connected {
                        // Connecting begins anew, and the server forgets by itself.
                        state.saying = false;
                        return;
                    } else {
                        let pause = limited.unwrap_or(wait);
                        wait = (wait * 2).min(LAST_RETRY);
                        Some(pause)
                    }
                }
            }
        };
        let _ = sh.events.send(ClientEvent::DoingChanged);
        if let Some(pause) = pause
            && !paused(&sh, Instant::now() + pause).await
        {
            return;
        }
    }
}

/// Whether the server's answer `e` stays the same if it's said again. When it's `over`, only a
/// server without `doing.v1` settles that: in doubt, friends may still see it.
fn wont_be_taken(e: &ApiError, over: bool) -> bool {
    match e {
        ApiError::Status { status: 404, .. } => true,
        // Signed out, given up on after a while, or too often.
        ApiError::Status {
            status: 401 | 408 | 429,
            ..
        } => false,
        e => !over && e.is_refusal(),
    }
}

/// Wait until `until`, or until there's nothing to show friends any more, which never waits.
/// False once the client closes.
async fn paused(sh: &Shared, until: Instant) -> bool {
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(until) => return true,
            () = sh.cancel.cancelled() => return false,
            () = sh.doings.changed.notified() => {
                if sh.doings.lock().wanted().is_none() {
                    return true;
                }
            }
        }
    }
}

impl ClientHandle {
    /// Whether the server passes on to friends what someone does: look for it, and offer to
    /// show it, only then.
    pub fn server_has_doing(&self) -> bool {
        self.shared.doings.server.load(Ordering::Relaxed)
    }

    /// You do this now, or nothing any more. Friends see it once the server has it, and only
    /// while you're online or idle; told as [`ClientEvent::DoingChanged`]. Kept until this
    /// says otherwise or the app quits.
    pub fn set_doing(&self, doing: Option<Doing>) {
        if self.shared.offline {
            return;
        }
        self.shared.doings.lock().mine = doing;
        say(&self.shared);
    }

    /// What friends see you do from this device now, as far as the server took it.
    pub fn my_doing(&self) -> Option<Doing> {
        let state = self.shared.doings.lock();
        match &state.held {
            Held::This(doing) if state.connected && state.shows => Some(doing.clone()),
            _ => None,
        }
    }

    /// What your friend `user` does, as the server last said; nothing while disconnected.
    pub fn doing_of(&self, user: UserId) -> Option<Doing> {
        self.shared.doings.lock().friends.get(&user).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing(name: &str) -> Doing {
        Doing {
            kind: DoingKind::Playing,
            name: DoingName::parse(name).unwrap(),
        }
    }

    #[test]
    fn it_goes_out_only_while_connected_and_shown() {
        let mut state = State {
            mine: Some(playing("Hades II")),
            ..State::default()
        };
        assert_eq!(state.next(), None, "not connected");
        state.connected = true;
        assert_eq!(state.next(), None, "on Do Not Disturb");
        state.shows = true;
        assert_eq!(state.next(), Some(Some(playing("Hades II"))));
        state.held = Held::This(playing("Hades II"));
        assert_eq!(state.next(), None, "said");
        state.shows = false;
        assert_eq!(state.next(), Some(None), "over");
    }

    /// Over is over once the server says so: friends may still see what it wasn't told of.
    #[test]
    fn that_its_over_is_said_until_the_server_took_it() {
        let answer = |status| ApiError::Status {
            status,
            code: yapp_protocol::http::ErrorCode::InvalidRequest,
            message: String::new(),
            retry_after_s: None,
            limit: None,
            user_id: None,
        };
        assert!(wont_be_taken(&answer(400), false), "a refused name");
        for status in [400, 401, 403, 408, 429, 500] {
            assert!(!wont_be_taken(&answer(status), true), "{status}");
        }
        for status in [401, 408, 429, 503] {
            assert!(!wont_be_taken(&answer(status), false), "{status}");
        }
        for over in [true, false] {
            assert!(wont_be_taken(&answer(404), over), "a server without it");
        }
    }

    /// Do Not Disturb and back, before anything could be said of it: the server dropped it.
    #[test]
    fn what_the_server_may_have_forgotten_is_said_again() {
        let mut state = State {
            mine: Some(playing("Hades II")),
            held: Held::This(playing("Hades II")),
            connected: true,
            shows: true,
            ..State::default()
        };
        state.unsure();
        assert_eq!(state.next(), Some(Some(playing("Hades II"))));
        state.held = Held::Nothing;
        state.mine = None;
        state.unsure();
        assert_eq!(
            state.next(),
            None,
            "it held nothing, so there's nothing to end"
        );
    }

    #[test]
    fn only_what_this_app_can_show_is_read() {
        let read = |kind, name: &str| {
            Doing::read(DoingDto {
                kind,
                name: name.into(),
            })
        };
        assert_eq!(
            read(DoingKind::Playing, "Hades II"),
            Some(playing("Hades II"))
        );
        assert_eq!(read(DoingKind::Unknown, "A song"), None);
        assert_eq!(read(DoingKind::Playing, "Hades\nII"), None);
        assert_eq!(read(DoingKind::Playing, &"x".repeat(65)), None);
    }
}
