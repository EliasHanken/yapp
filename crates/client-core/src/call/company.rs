//! Who watches which screen in your call, as the server says it (`voice.company.v1`), for the
//! app to show: nobody watches unseen. Held in memory, for the call you're in and no longer.
//! That you watch is said by the driver, before a picture is received
//! (`call/driver/watching.rs`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use yapp_domain::UserId;
use yapp_protocol::company::VoiceCompanyDto;
use yapp_protocol::version::VOICE_COMPANY;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

#[derive(Debug, Default)]
pub(crate) struct Company {
    /// The server knows it and so does this app, as of the last connection.
    server_has: AtomicBool,
    /// What it said last, whichever call that was about.
    said: Mutex<Option<VoiceCompanyDto>>,
}

impl Company {
    fn said(&self) -> MutexGuard<'_, Option<VoiceCompanyDto>> {
        self.said.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn server_has(&self) -> bool {
        self.server_has.load(Ordering::Relaxed)
    }
}

/// After `ready`: note whether the server `has` it. What's true now is said anew.
pub(crate) fn connected(sh: &Shared, has: bool) {
    let company = &sh.calls.company;
    let has = has && sh.api.speaks(VOICE_COMPANY);
    company.server_has.store(has, Ordering::Relaxed);
    *company.said() = None;
}

/// The server said who is with whom in a call. It may come before the word that you're in.
pub(crate) fn received(sh: &std::sync::Arc<Shared>, now: VoiceCompanyDto) {
    let watchers = now.shares.iter().flat_map(|share| &share.watchers);
    crate::voice::learn_unknown(sh, watchers.chain(&now.silent).copied());
    let changed = sh.calls.company.said().as_ref() != Some(&now);
    if changed {
        *sh.calls.company.said() = Some(now);
        let _ = sh.events.send(ClientEvent::VoiceChanged);
    }
}

/// Out of every call, nothing of the last one is held.
pub(crate) fn forget_the_past(sh: &Shared) {
    if sh.voice.here().is_none() && sh.voice.joining().is_none() {
        *sh.calls.company.said() = None;
    }
}

/// `look` at what the server says of your call; `None` while that isn't known.
fn here<R>(sh: &Shared, look: impl FnOnce(&VoiceCompanyDto) -> R) -> Option<R> {
    let room = sh.voice.here().filter(|_| sh.voice.seats_known())?;
    let said = sh.calls.company.said();
    said.as_ref().filter(|s| s.channel_id == room).map(look)
}

/// Who watches `user`'s share; `None` while that isn't known.
pub(crate) fn watchers(sh: &Shared, user: UserId) -> Option<Vec<UserId>> {
    here(sh, |said| {
        let share = said.shares.iter().find(|share| share.user_id == user);
        share.map(|s| s.watchers.clone()).unwrap_or_default()
    })
}

impl ClientHandle {
    /// Whether everyone in a call here reads who watches a screen, as of the last connection:
    /// say so before one is opened.
    pub fn says_who_watches(&self) -> bool {
        self.shared.calls.company.server_has()
    }

    /// Who watches the screen `user` shares in your call, yourself included; `None` where that
    /// isn't known ([`says_who_watches`](Self::says_who_watches), or offline). Changes come
    /// with [`ClientEvent::VoiceChanged`].
    pub fn share_watchers(&self, user: UserId) -> Option<Vec<UserId>> {
        watchers(&self.shared, user)
    }

    /// The server may have restarted so recently that someone who watched all through it isn't
    /// back to say so: whoever isn't in [`share_watchers`](Self::share_watchers) may watch
    /// all the same. [`ClientEvent::VoiceChanged`] says when that's over.
    pub fn watchers_coming_back(&self) -> bool {
        let voice = &self.shared.voice;
        self.says_who_watches() && voice.watchers_back_in(std::time::Instant::now()).is_some()
    }

    /// Those in your call whose app is too old to say what it watches: one of them may watch
    /// without being named.
    pub fn cant_say_they_watch(&self) -> Vec<UserId> {
        here(&self.shared, |said| said.silent.clone()).unwrap_or_default()
    }

    /// Pretend that the server says who watches, or that it's from before that.
    #[cfg(feature = "testing")]
    pub fn pretend_server_says_who_watches(&self, has: bool) {
        connected(&self.shared, has);
    }

    /// Pretend the server said who is with whom in a call.
    #[cfg(feature = "testing")]
    pub fn pretend_company(&self, now: VoiceCompanyDto) {
        received(&self.shared, now);
    }
}
