//! Talking aside in a call: a few people in it hear you, and nobody else
//! (docs/plans/2026-12-22-side-talk.md, `voice.aside.v1`).
//!
//! You choose them first ([`ClientHandle::talk_aside_to`]), then hold a key while you talk
//! ([`ClientHandle::hold_aside`]). The server says who may be chosen and tells everyone in
//! the call of it; the engine sees to it that only they get the sound ([`Call::talk_aside`]);
//! `driver/aside.rs` keeps the two together.
//!
//! While you hold the key the room hears nothing of you, whatever becomes of the rest: a
//! word meant for a few is rather lost than heard by all.
//!
//! [`Call::talk_aside`]: super::Call::talk_aside

use std::collections::BTreeSet;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;
use yapp_domain::UserId;
use yapp_protocol::aside::MAX_ASIDE;
use yapp_protocol::http::ErrorCode;
use yapp_protocol::version::VOICE_ASIDE;

use super::CallCommand;
use crate::api::ApiError;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::{ClientError, sentence};

/// Where this device keeps the key that's held to talk aside.
const KEY_PREF: &str = "voice.aside_key";

/// Whom an engine lets hear what ([`super::Call::talk_aside`]), by the media server's names
/// for them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Aside {
    /// Those you talk aside to; none: you're done with it.
    pub to: BTreeSet<String>,
    /// Everyone in the call, who may have your ordinary microphone and all else you send.
    /// Someone may be here before they're in the media server's room.
    pub everyone: BTreeSet<String>,
    /// You hold the key: the room hears nothing of you, whoever else does.
    pub held: bool,
    /// Those in `to` may hear you while it's held.
    pub may_talk: bool,
}

/// How far an engine is with it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AsideWay {
    /// You talk aside to nobody.
    #[default]
    Off,
    /// Nobody would hear you yet: it's being made ready, for the first time or after a lost
    /// connection.
    GettingReady,
    /// They'd hear you.
    Ready,
    /// They hear you.
    Open,
    /// It couldn't be made ready, and is tried again now and then.
    Failed,
}

/// Whom you talk aside to in the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TalkingAside {
    /// In order of their ids. It gets shorter when one of them can't be reached any more;
    /// empty while you still hold the key and nobody is left: then nobody hears you.
    pub to: Vec<UserId>,
    /// You hold the key, so the room doesn't hear you.
    pub held: bool,
    /// Whether they do, or would. Never [`AsideWay::Open`] while they can't be told.
    pub way: AsideWay,
    /// Why they don't, though you hold the key, as a sentence. Until you let go.
    pub refused: Option<String>,
}

/// Why you can't talk aside to those you chose. Whom you had chosen before stands, but for
/// those you left out.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AsideError {
    /// One of them can't be reached aside, as a sentence. Why isn't said. `who` if they're
    /// in the call, to go on without them.
    #[error("{message}")]
    Unreachable {
        who: Option<UserId>,
        message: String,
    },
    /// The server said no, or couldn't be asked, as a sentence.
    #[error("{0}")]
    Refused(String),
    #[error("You're not in a call.")]
    NotInCall,
    /// You chose again, or were done with it, before this was answered.
    #[error("You chose someone else since.")]
    Replaced,
}

impl AsideError {
    pub(crate) fn of(e: ApiError) -> AsideError {
        match e {
            ApiError::Status {
                code: ErrorCode::AsideUnreachable,
                message,
                user_id: who,
                ..
            } => AsideError::Unreachable {
                who,
                message: sentence(&message),
            },
            e => AsideError::Refused(refusal(e)),
        }
    }
}

/// Why the server didn't, in words to show.
pub(crate) fn refusal(e: ApiError) -> String {
    match e {
        // By this device it isn't.
        ApiError::Status {
            code: ErrorCode::NotFound,
            ..
        } => "This device isn't in the call any more.".into(),
        e => sentence(&ClientError::from(e).to_string()),
    }
}

/// What the app asks for.
pub(crate) enum AsideWord {
    Choose(BTreeSet<UserId>, oneshot::Sender<Result<(), AsideError>>),
    End,
    /// The key went down, or up: which, [`Key`] says.
    Key,
}

/// The key, and how often it went down or up, so that a new press is told from one that
/// goes on.
#[derive(Debug, Default)]
pub(crate) struct Key(AtomicU64);

/// It as of one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Pressed(u64);

impl Pressed {
    pub(crate) fn is_down(self) -> bool {
        self.0 % 2 == 1
    }
}

impl Key {
    pub(crate) fn now(&self) -> Pressed {
        Pressed(self.0.load(Ordering::SeqCst))
    }

    /// It's `held` from now on, or not. Whether that's news.
    fn is_held(&self, held: bool) -> bool {
        let next = |n| (Pressed(n).is_down() != held).then_some(n + 1);
        let order = Ordering::SeqCst;
        self.0.try_update(order, order, next).is_ok()
    }

    /// Nothing here hears of it any more: as if it went up.
    pub(crate) fn let_go(&self) {
        self.is_held(false);
    }
}

/// See [`super::Call::shuts_the_room`].
pub type ShutsTheRoom = Arc<dyn Fn() + Send + Sync>;

/// Shuts the room out as the key goes down, on the spot: the driver may be busy, and your
/// first word would go to everyone.
#[derive(Default)]
pub(crate) struct AtOnce(Mutex<Shutting>);

#[derive(Default)]
pub(crate) struct Shutting {
    /// How, while there's a call and someone is chosen or asked for.
    pub(crate) how: Option<ShutsTheRoom>,
    /// It was, and the call hasn't been told since how it stands.
    pub(crate) done: bool,
}

impl fmt::Debug for AtOnce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("AtOnce").field(&self.lock().done).finish()
    }
}

impl AtOnce {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Shutting> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn shut(&self) {
        let mut shutting = self.lock();
        if let Some(how) = shutting.how.clone() {
            how();
            shutting.done = true;
        }
    }
}

/// What the app is shown of it.
#[derive(Debug, Default)]
pub(crate) struct AsideShown {
    pub(crate) yours: Option<TalkingAside>,
    /// As the engine last said.
    pub(crate) way: AsideWay,
    /// Whom you can't hear.
    pub(crate) unheard: Vec<UserId>,
}

/// After `ready`: note whether the server knows it, if this app does.
pub(crate) fn known(sh: &Shared, server_has: bool) {
    let may = server_has && sh.api.speaks(VOICE_ASIDE);
    sh.calls.server_asides.store(may, Ordering::Relaxed);
}

impl ClientHandle {
    /// Whether you can talk aside in calls on this server, as of the last connection: offer
    /// it only then.
    pub fn server_has_asides(&self) -> bool {
        self.shared.calls.server_asides.load(Ordering::Relaxed)
    }

    /// Talk aside to `to` from now on, one to [`MAX_ASIDE`] others in your call, in place of
    /// whoever you had chosen. Nothing is heard before you hold the key
    /// ([`hold_aside`](Self::hold_aside)). They stay chosen until
    /// [`end_aside`](Self::end_aside) or the end of the call; whoever can't be reached any
    /// more goes ([`talking_aside`](Self::talking_aside)).
    pub async fn talk_aside_to(&self, to: &[UserId]) -> Result<(), AsideError> {
        if !self.server_has_asides() {
            let e = ClientError::ServerOutdated;
            return Err(AsideError::Refused(sentence(&e.to_string())));
        }
        self.ensure_not_trying_out()
            .map_err(|e| AsideError::Refused(sentence(&e.to_string())))?;
        let to: BTreeSet<UserId> = to.iter().copied().collect();
        if to.is_empty() || to.len() > MAX_ASIDE || to.contains(&self.shared.user.id) {
            let why = format!("Choose 1 to {MAX_ASIDE} others in the call.");
            return Err(AsideError::Refused(why));
        }
        let (reply, answer) = oneshot::channel();
        self.aside_word(AsideWord::Choose(to, reply));
        answer.await.unwrap_or(Err(AsideError::NotInCall))
    }

    /// You're done talking aside. Still holding the key, nobody hears you until you let go.
    pub fn end_aside(&self) {
        self.aside_word(AsideWord::End);
    }

    /// You hold the key, or let go of it. While you do, those you chose hear you if they can
    /// ([`talking_aside`](Self::talking_aside)), and the room doesn't; it hears you again a
    /// moment after you let go, unless you're muted. Nothing happens if you chose nobody; while
    /// you're choosing the first of them, nobody hears you until they can.
    ///
    /// Only letting go ends it, not another call nor a lost connection. So say that too when
    /// the key can't be seen any more, as when the window loses the keyboard.
    ///
    /// While you hold the key for asking a bot aloud ([`Self::begin_ask`]) it can't begin: the one
    /// key at a time.
    pub fn hold_aside(&self, held: bool) {
        if held && self.shared.calls.asks.takes_your_voice() {
            return;
        }
        if self.shared.calls.aside_key.is_held(held) {
            if held {
                self.shared.calls.at_once.shut();
            }
            self.aside_word(AsideWord::Key);
        }
    }

    /// Whom you talk aside to in the call, if anyone. Changes come with
    /// [`ClientEvent::AsideChanged`].
    pub fn talking_aside(&self) -> Option<TalkingAside> {
        self.shared.calls.aside().yours.clone()
    }

    /// Who in your call you should hear and can't: they keep it from you, or the connection
    /// is bad, which can't be told apart. Changes come with [`ClientEvent::AsideChanged`].
    pub fn unheard(&self) -> Vec<UserId> {
        self.shared.calls.aside().unheard.clone()
    }

    /// Whether others may talk aside to you, from the server.
    pub async fn reachable_aside(&self) -> Result<bool, ClientError> {
        Ok(self.shared.api.aside_settings().await?.reachable)
    }

    /// Choose whether others may talk aside to you, on all your devices. Turned off, whoever
    /// does is cut off at once.
    pub async fn set_reachable_aside(&self, reachable: bool) -> Result<(), ClientError> {
        self.ensure_not_trying_out()?;
        Ok(self.shared.api.set_aside_settings(reachable).await?)
    }

    /// The key that's held to talk aside, in the app's own notation (the client only keeps
    /// it), on this device. None until one is set.
    pub fn aside_key(&self) -> Option<String> {
        let stored = self.shared.cache.pref(KEY_PREF).ok().flatten();
        stored.filter(|key| !key.is_empty())
    }

    /// Set that key, or clear it with `None`. What's held stays held: that's by the key that
    /// went down, whichever is set since.
    pub async fn set_aside_key(&self, key: Option<&str>) -> Result<(), ClientError> {
        let key = key.unwrap_or_default();
        self.shared.cache.set_pref(KEY_PREF, key).await?;
        let _ = self.shared.events.send(ClientEvent::AsideChanged);
        Ok(())
    }

    fn aside_word(&self, word: AsideWord) {
        self.shared.calls.command(CallCommand::Aside(word));
    }
}

/// Changes what the app is shown, and tells it if that made a difference.
pub(crate) fn show(sh: &Shared, change: impl FnOnce(&mut AsideShown) -> bool) {
    let changed = change(&mut sh.calls.aside());
    if changed {
        let _ = sh.events.send(ClientEvent::AsideChanged);
    }
}
