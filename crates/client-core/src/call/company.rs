//! Who watches which screen in your call (`voice.company.v1`), and who shares only sound and
//! who listens (`voice.listen.v1`), as the server says it, for the app to show: nobody
//! watches or listens unseen. Held in memory, for the call you're in and no longer. That you
//! do is said by the driver, before anything is received (`call/driver/watching.rs` and
//! `listening.rs` there).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use yapp_domain::UserId;
use yapp_protocol::company::{OnlySoundDto, VoiceCompanyDto};
use yapp_protocol::version::{SHARE_SECOND, SHARE_SOUND, VOICE_COMPANY, VOICE_LISTEN};

use super::ShareId;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

#[derive(Debug, Default)]
pub(crate) struct Company {
    /// The server knows it and so does this app, as of the last connection.
    server_has: AtomicBool,
    /// Likewise sharing only sound, and listening.
    server_has_sounds: AtomicBool,
    /// Likewise a second share from each person.
    server_has_second_share: AtomicBool,
    /// Likewise that a share has sound.
    server_has_share_sound: AtomicBool,
    /// What it said last, and in which of your stays ([`crate::voice::Voices::stay`]).
    said: Mutex<Option<Said>>,
}

#[derive(Debug, PartialEq, Eq)]
struct Said {
    stay: u64,
    now: VoiceCompanyDto,
}

impl Company {
    fn said(&self) -> MutexGuard<'_, Option<Said>> {
        self.said.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn server_has(&self) -> bool {
        self.server_has.load(Ordering::Relaxed)
    }

    pub(crate) fn server_has_sounds(&self) -> bool {
        self.server_has_sounds.load(Ordering::Relaxed)
    }

    pub(crate) fn server_has_second_share(&self) -> bool {
        self.server_has_second_share.load(Ordering::Relaxed)
    }

    pub(super) fn server_has_share_sound(&self) -> bool {
        self.server_has_share_sound.load(Ordering::Relaxed)
    }

    pub(super) fn let_two_share(&self, lets: bool) {
        self.server_has_second_share.store(lets, Ordering::Relaxed);
    }
}

/// After `ready`: note whether the server is one that `has` a feature. What's true now is
/// said anew.
pub(crate) fn connected(sh: &Shared, has: impl Fn(&str) -> bool) {
    let company = &sh.calls.company;
    let has = |feature| has(feature) && sh.api.speaks(feature);
    let watching = has(VOICE_COMPANY);
    let sounds = watching && has(VOICE_LISTEN);
    company.server_has.store(watching, Ordering::Relaxed);
    company.server_has_sounds.store(sounds, Ordering::Relaxed);
    company.let_two_share(has(SHARE_SECOND));
    let share_sound = has(SHARE_SOUND);
    (company.server_has_share_sound).store(share_sound, Ordering::Relaxed);
    *company.said() = None;
}

/// The server said who is with whom in a call. It may come before the word that you're in.
pub(crate) fn received(sh: &std::sync::Arc<Shared>, now: VoiceCompanyDto) {
    let shares = now.shares.iter().chain(&now.second_shares);
    let watchers = shares.flat_map(|share| &share.watchers);
    let sounds = now.sounds.iter();
    let listening = sounds.flat_map(|sound| sound.listeners.iter().chain([&sound.user_id]));
    let people = watchers.chain(&now.silent).chain(listening);
    crate::voice::learn_unknown(sh, people.copied());
    let mut yours = now.sounds.iter().filter(|s| s.user_id == sh.user.id);
    sh.calls.only_sound_seen(yours.next());
    // Of an earlier stay in the same room, it says nothing of now. The word on the new seat is
    // followed by a list of its own.
    let Some(stay) = sh.voice.stay_spoken_of() else {
        return;
    };
    let said = Some(Said { stay, now });
    let before = std::mem::replace(&mut *sh.calls.company.said(), said);
    if before != *sh.calls.company.said() {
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
    let (room, stay) = sh.voice.here_now();
    let room = room.filter(|_| sh.voice.seats_known())?;
    let said = sh.calls.company.said();
    let said = said.as_ref().filter(|s| s.stay == stay)?;
    (said.now.channel_id == room).then(|| look(&said.now))
}

/// Who watches the share `of`; `None` while that isn't known.
pub(crate) fn watchers(sh: &Shared, of: ShareId) -> Option<Vec<UserId>> {
    here(sh, |said| {
        let mut shares = said.shares_in(of.slot).iter();
        let share = shares.find(|share| share.user_id == of.user);
        share.map(|s| s.watchers.clone()).unwrap_or_default()
    })
}

/// The most lines of your own first share that somebody watching it can use.
pub(crate) fn your_share_up_to(sh: &Shared) -> u32 {
    let most = here(sh, |said| {
        let yours = said.shares.iter().find(|share| share.user_id == sh.user.id);
        yours?.up_to
    });
    most.flatten().unwrap_or(super::share::USUAL_LINES)
}

/// Those who share only sound; `None` while that isn't known. The server tells whoever knows of
/// watching, so an app that can't listen leaves it out here.
pub(crate) fn sounds(sh: &Shared) -> Option<Vec<OnlySoundDto>> {
    let known = sh.calls.company.server_has_sounds();
    here(sh, |said| said.sounds.clone()).filter(|_| known)
}

impl ClientHandle {
    /// Whether everyone in a call here reads who watches a screen, as of the last connection:
    /// say so before one is opened.
    pub fn says_who_watches(&self) -> bool {
        self.shared.calls.company.server_has()
    }

    /// Whether it's known who is with whom in your call. Not yet just after you came in, nor
    /// while you're offline.
    pub fn company_known(&self) -> bool {
        here(&self.shared, |_| ()).is_some()
    }

    /// Who watches the share `of` in your call, yourself included; `None` where that
    /// isn't known ([`says_who_watches`](Self::says_who_watches), or offline). Changes come
    /// with [`ClientEvent::VoiceChanged`].
    pub fn share_watchers(&self, of: impl Into<ShareId>) -> Option<Vec<UserId>> {
        watchers(&self.shared, of.into())
    }

    /// The server may have restarted so recently that someone who watched all through it isn't
    /// back to say so: whoever isn't in [`share_watchers`](Self::share_watchers) may watch
    /// all the same. [`ClientEvent::VoiceChanged`] says when that's over.
    pub fn watchers_coming_back(&self) -> bool {
        let voice = &self.shared.voice;
        self.says_who_watches() && voice.watchers_back_in(std::time::Instant::now()).is_some()
    }

    /// Those in your call whose app is too old to say what it watches: one of them may watch
    /// without being named. Empty too where that isn't known
    /// ([`company_known`](Self::company_known)).
    pub fn cant_say_they_watch(&self) -> Vec<UserId> {
        here(&self.shared, |said| said.silent.clone()).unwrap_or_default()
    }

    /// Pretend that the server says who watches and who listens, or that it's from before
    /// that.
    #[cfg(feature = "testing")]
    pub fn pretend_server_says_who_watches(&self, has: bool) {
        connected(&self.shared, |_| has);
    }

    /// Pretend the server said who is with whom in a call.
    #[cfg(feature = "testing")]
    pub fn pretend_company(&self, now: VoiceCompanyDto) {
        received(&self.shared, now);
    }
}
