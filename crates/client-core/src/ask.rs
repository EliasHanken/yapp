//! Asking a bot aloud in a call (docs/research/speech-to-text.md, `voice.ask.v1`): you hold a key
//! and speak, this computer makes text of it ([`crate::speech`]), and the text goes as your
//! message to an agent or another bot, in the call's own chat.
//!
//! - Only while it's held, and only your own voice. Whoever is muted stays muted.
//! - As long as it's held the call doesn't hear you, whatever became of what you ask: sent, thrown
//!   away, refused or failed, and in the next call too ([`crate::call::OwnVoice`]). Only letting go
//!   ([`ClientHandle::let_go_of_ask`]) ends that.
//! - The sound goes to the port and nowhere else, and is gone once it did. No words of it are in
//!   the log.
//! - The message is one you could have written: it has your rights and no others, and whether it's
//!   an order is the agent's to decide, by whose agent it is.
//! - Before it leaves this computer all of it is in sight for a moment ([`HOLD`]), and can be taken
//!   back. Where that can't be, it waits for you to send it ([`ByHand`]).
//!
//! [`ClientHandle::begin_ask`] is one way to begin. Another, such as an agent hearing its name,
//! would call it too, and bring its own idea of when it's over.

mod one;
#[cfg(any(test, feature = "testing"))]
pub mod pretend;
pub(crate) mod telling;
#[cfg(test)]
mod tests;
mod text;

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::watch;
use yapp_domain::{ChannelId, UserId};

use crate::cache::Cache;
use crate::call::{OwnVoice, Withheld};
use crate::client::{ClientEvent, ClientHandle};
use crate::error::{ClientError, sentence};
use crate::speech::{Language, NoSpeech, Readiness, Speech, Words};
use one::One;

/// How long what was understood is in sight, and can be taken back, before it goes.
pub const HOLD: Duration = Duration::from_secs(3);
/// Where this device keeps the key that's held to ask.
const KEY_PREF: &str = "voice.ask_key";
/// And whom you asked last.
const LAST_PREF: &str = "voice.ask_last";
/// And in which language, if you chose one.
const LANGUAGE_PREF: &str = "voice.ask_language";

/// What you're asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    /// The bot it's for.
    pub to: UserId,
    /// The room whose call you're in, where it goes.
    pub channel: ChannelId,
    pub step: AskStep,
    /// What was understood so far.
    pub words: Words,
}

/// How far it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskStep {
    /// You hold it, and nothing is heard yet: the microphone is opening.
    Opening,
    /// What you say is heard.
    Listening,
    /// You let go, and the last words are being understood.
    Understanding,
    /// It goes once all of it was in sight for [`HOLD`] ([`ClientHandle::ask_is_shown`]), unless
    /// you take it back.
    Waiting,
    /// It only goes if you send it yourself ([`ClientHandle::send_ask`]).
    ByHand(ByHand),
}

/// Why it doesn't go by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByHand {
    /// You hadn't let go when it was full: maybe you weren't done, or forgot about it.
    Lasted,
    /// There isn't room to show all of it at once.
    TooLong,
    /// The bot can't read it any more.
    BotGone,
}

impl AskStep {
    /// What you say is for it. Whether the call hears you is another thing:
    /// [`ClientHandle::asking_silences_you`].
    pub fn is_listening(self) -> bool {
        matches!(self, AskStep::Opening | AskStep::Listening)
    }
}

/// How it ended. Never with a word of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskEnd {
    /// It's on its way, as any message is.
    Sent,
    /// You threw it away or took it back, or the call it was in is over.
    ThrownAway,
    /// Nothing was understood.
    Nothing,
    /// It couldn't be done: why, as a sentence.
    Failed(String),
}

/// Why it can't begin, as a sentence.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AskError {
    #[error("Join a call to ask aloud.")]
    NotInCall,
    #[error("You may not speak in this call.")]
    MayNotSpeak,
    /// You're talking aside, or asking already.
    #[error("Let go of the other key first.")]
    Busy,
    /// What you said before is there for you to send.
    #[error("Send what you said before, or throw it away, and then ask again.")]
    Waits,
    #[error("Only an agent or another bot can be asked aloud.")]
    NotABot,
    #[error(transparent)]
    NoSpeech(#[from] NoSpeech),
    /// The person has to be asked by the system first ([`ClientHandle::allow_speech`]).
    #[error("Your Mac asks you first whether YAPP may turn speech into text.")]
    ToAllow,
    /// The system needs a model for this language first ([`ClientHandle::fetch_speech`]).
    #[error("Your Mac needs a speech model from Apple first, for {0}.")]
    ToFetch(String),
    #[error("{0}")]
    Refused(String),
}

/// What you want of it. Each goes over those before it, and none back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Wish {
    Hold,
    LetGo,
    /// It goes now, as it is.
    Send,
    ThrowAway,
}

/// What the app has of it on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Shown {
    /// Nothing, or what was there before.
    #[default]
    Not,
    Whole,
    /// There's no room for all of it.
    InPart,
}

/// All there is of asking in one client.
#[derive(Default)]
pub(crate) struct Asks {
    /// The port, and where what it takes is run: the app asks from threads of its own.
    speech: OnceLock<(Speech, Handle)>,
    inner: Mutex<Inner>,
    /// You hold what's held to ask, whatever becomes of it. Changed with `inner` locked.
    held: watch::Sender<bool>,
    telling: telling::Telling,
}

#[derive(Default)]
struct Inner {
    /// Your voice in the call that's up.
    voice: Option<Arc<dyn OwnVoice>>,
    /// There while you hold it: that call gets nothing of you.
    withheld: Option<Arc<dyn Withheld>>,
    /// Whether the port could begin, as last looked at.
    readiness: Option<Readiness>,
    /// How many looks at it were begun, and which of them said last how it stands.
    looks: (u64, u64),
    /// Those it could understand, as last looked at.
    languages: Vec<Language>,
    /// A model is being fetched because you said so.
    fetching: bool,
    now: Option<Now>,
    /// How many there were.
    count: u64,
}

impl Inner {
    /// The newest, if it's `number`: one before it may still be on its way.
    fn if_newest(&mut self, number: u64) -> Option<&mut Now> {
        self.now.as_mut().filter(|now| now.number == number)
    }
}

/// The one that's shown.
struct Now {
    number: u64,
    asking: Asking,
    /// It goes without your doing.
    goes_by_itself: bool,
    wish: watch::Sender<Wish>,
    shown: watch::Sender<Shown>,
}

impl Now {
    fn wish(&self, wish: Wish) {
        self.wish.send_if_modified(|was| {
            let news = wish > *was;
            *was = wish.max(*was);
            news
        });
    }

    fn is_shown(&self, shown: Shown) {
        (self.shown).send_if_modified(|was| std::mem::replace(was, shown) != shown);
    }
}

impl fmt::Debug for Asks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let asking = self.lock().now.as_ref().map(|now| now.asking.clone());
        f.debug_tuple("Asks").field(&asking).finish()
    }
}

impl Asks {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// To be called where tokio runs.
    pub(crate) fn set_speech(&self, speech: Speech, language: Option<&str>) {
        speech.choose(language);
        let _ = self.speech.set((speech, Handle::current()));
    }

    /// The call that's up has this way to your voice; `None`: it's over. Held through the end of
    /// one call, the next hears nothing of you either, from this on.
    pub(crate) fn voice_is(&self, voice: Option<Arc<dyn OwnVoice>>) {
        let mut inner = self.lock();
        inner.voice = voice;
        self.withhold(&mut inner);
    }

    /// Nothing of you for the call while it's held, and again when it isn't.
    fn withhold(&self, inner: &mut Inner) {
        let voice = inner.voice.as_ref().filter(|_| *self.held.borrow());
        inner.withheld = voice.map(|voice| voice.withhold());
    }

    /// You hold it from now on, or let go. Whether that's news.
    fn hold(&self, held: bool) -> bool {
        let mut inner = self.lock();
        let news = self.held.send_replace(held) != held;
        if news {
            self.withhold(&mut inner);
        }
        news
    }

    /// Whether the call doesn't hear you because of it.
    pub(crate) fn takes_your_voice(&self) -> bool {
        *self.held.borrow()
    }

    /// Comes back once it's held.
    pub(crate) async fn held(&self) {
        let mut held = self.held.subscribe();
        // The other end is here, for as long as this is.
        let _ = held.wait_for(|held| *held).await;
    }

    fn wish(&self, wish: Wish) {
        if let Some(now) = &self.lock().now {
            now.wish(wish);
        }
    }
}

/// The language chosen on this device, if one was.
pub(crate) fn language(cache: &Cache) -> Option<String> {
    cache.pref(LANGUAGE_PREF).ok().flatten()
}

impl ClientHandle {
    /// Whether text can be made of speech here, as last looked at ([`Self::look_at_speech`]);
    /// `None` before that.
    pub fn speech_readiness(&self) -> Option<Readiness> {
        let asks = &self.shared.calls.asks;
        match asks.speech.get() {
            None => Some(Readiness::Not(NoSpeech::NotHere)),
            Some(_) => {
                let inner = asks.lock();
                match inner.readiness.clone() {
                    Some(Readiness::ToFetch { language }) if inner.fetching => {
                        Some(Readiness::Fetching { language })
                    }
                    readiness => readiness,
                }
            }
        }
    }

    /// Looks again whether text can be made of speech here. The person is asked nothing. A change
    /// comes with [`ClientEvent::AskChanged`].
    pub async fn look_at_speech(&self) {
        let Some((speech, _)) = self.shared.calls.asks.speech.get().cloned() else {
            return;
        };
        let number = {
            let (begun, _) = &mut self.shared.calls.asks.lock().looks;
            *begun += 1;
            *begun
        };
        let look = move || (speech.readiness(), speech.languages());
        let looked = tokio::task::spawn_blocking(look).await;
        let (readiness, languages) =
            looked.unwrap_or((Readiness::Not(NoSpeech::Failed), Vec::new()));
        let news = {
            let mut inner = self.shared.calls.asks.lock();
            // One that began after this one saw more than this, which took its time.
            if number < inner.looks.1 {
                return;
            }
            inner.looks.1 = number;
            let news = inner.readiness.as_ref() != Some(&readiness) || inner.languages != languages;
            (inner.readiness, inner.languages) = (Some(readiness), languages);
            news
        };
        if news {
            let _ = self.shared.events.send(ClientEvent::AskChanged);
        }
    }

    /// Have the system ask the person whether YAPP may make text of speech, and wait for the
    /// answer. Only from something they chose, that says so.
    pub async fn allow_speech(&self) -> Result<(), NoSpeech> {
        let speech = self.shared.calls.asks.speech.get().cloned();
        let (speech, _) = speech.ok_or(NoSpeech::NotHere)?;
        let answer = speech.allow().await;
        self.look_at_speech().await;
        answer
    }

    /// Your languages that can be understood here, as last looked at.
    pub fn speech_languages(&self) -> Vec<Language> {
        self.shared.calls.asks.lock().languages.clone()
    }

    /// Understand `language` (its id) from now on, on this device.
    pub async fn choose_speech_language(&self, language: &str) -> Result<(), ClientError> {
        self.shared.cache.set_pref(LANGUAGE_PREF, language).await?;
        if let Some((speech, _)) = self.shared.calls.asks.speech.get() {
            speech.choose(Some(language));
        }
        self.look_at_speech().await;
        Ok(())
    }

    /// Have the system fetch what it needs for that language, and wait for it. Only from something
    /// you chose, that says what comes and from whom.
    pub async fn fetch_speech(&self) -> Result<(), NoSpeech> {
        let asks = &self.shared.calls.asks;
        let speech = asks.speech.get().cloned();
        let (speech, _) = speech.ok_or(NoSpeech::NotHere)?;
        if std::mem::replace(&mut asks.lock().fetching, true) {
            return Ok(());
        }
        let _ = self.shared.events.send(ClientEvent::AskChanged);
        // It looks first what's there, which may take the system a moment.
        let fetched = match tokio::task::spawn_blocking(move || speech.fetch()).await {
            Ok(fetching) => fetching.await,
            Err(_) => Err(NoSpeech::Failed),
        };
        self.look_at_speech().await;
        asks.lock().fetching = false;
        let _ = self.shared.events.send(ClientEvent::AskChanged);
        fetched
    }

    /// You hold the key, and speak to the bot `to` from now on. What you say is listened to until
    /// [`Self::let_go_of_ask`] or [`Self::throw_ask_away`], and for 50 seconds at most. How it
    /// stands is [`Self::asking`]; how it ended comes with [`ClientEvent::AskEnded`].
    ///
    /// The call hears nothing of you from the moment this returns until
    /// [`Self::let_go_of_ask`], also if it couldn't begin: whoever holds the key believes so.
    ///
    /// One before it that would go by itself in a moment goes now, as it was understood.
    pub fn begin_ask(&self, to: UserId) -> Result<(), AskError> {
        if self.shared.calls.asks.hold(true) {
            let _ = self.shared.events.send(ClientEvent::AskChanged);
        }
        self.listen_for(to)
    }

    fn listen_for(&self, to: UserId) -> Result<(), AskError> {
        let sh = &self.shared;
        let asks = &sh.calls.asks;
        self.ensure_not_trying_out()
            .map_err(|e| AskError::Refused(sentence(&e.to_string())))?;
        let (speech, runtime) = asks.speech.get().ok_or(NoSpeech::NotHere)?;
        let _runs = runtime.enter();
        match self.speech_readiness() {
            Some(Readiness::Not(why)) => return Err(why.into()),
            Some(Readiness::ToAsk) => return Err(AskError::ToAllow),
            Some(Readiness::ToFetch { language } | Readiness::Fetching { language }) => {
                return Err(AskError::ToFetch(language));
            }
            Some(Readiness::Ready { .. }) | None => {}
        }
        let channel = sh.voice.here().ok_or(AskError::NotInCall)?;
        let bot = self.known_user(to).filter(|one| one.bot);
        let bot = bot.ok_or(AskError::NotABot)?;
        if sh.calls.aside_key.now().is_down() {
            return Err(AskError::Busy);
        }
        let mut inner = asks.lock();
        if let Some(before) = &inner.now {
            // Let go of, it may take a moment to notice.
            if before.asking.step.is_listening() && *before.wish.borrow() == Wish::Hold {
                return Err(AskError::Busy);
            }
            if !before.goes_by_itself {
                return Err(AskError::Waits);
            }
        }
        let withheld = inner.withheld.clone().ok_or(AskError::NotInCall)?;
        let voice = withheld.listen().ok_or(AskError::MayNotSpeak)?;
        if let Some(before) = inner.now.take() {
            before.wish(Wish::Send);
        }
        let (wish, wishes) = watch::channel(Wish::Hold);
        let (shown, is_shown) = watch::channel(Shown::Not);
        inner.count += 1;
        let number = inner.count;
        inner.now = Some(Now {
            number,
            asking: Asking {
                to,
                channel,
                step: AskStep::Opening,
                words: Words::default(),
            },
            goes_by_itself: true,
            wish,
            shown,
        });
        telling::say(sh, Some(to));
        drop(inner);
        let _ = sh.events.send(ClientEvent::AskChanged);
        let one = One {
            client: self.clone(),
            number,
            channel,
            bot: to,
            username: bot.username,
            wishes,
            shown: is_shown,
        };
        one.starts(speech.clone(), voice);
        let client = self.clone();
        crate::spawning::spawn(async move {
            let last = to.to_string();
            if let Err(e) = client.shared.cache.set_pref(LAST_PREF, &last).await {
                tracing::debug!(error = %e, "keeping whom you asked last");
            }
        });
        Ok(())
    }

    /// You let go: the call hears you again a moment later, unless you're muted. What was
    /// understood is shown, and sent once it could be read.
    pub fn let_go_of_ask(&self) {
        let asks = &self.shared.calls.asks;
        asks.wish(Wish::LetGo);
        if asks.hold(false) {
            let _ = self.shared.events.send(ClientEvent::AskChanged);
        }
    }

    /// Throw away what you're saying, or take back what still waits to be sent. Nothing of it
    /// leaves this computer. As long as you hold the key the call still doesn't hear you.
    pub fn throw_ask_away(&self) {
        self.shared.calls.asks.wish(Wish::ThrowAway);
    }

    /// Send what waits to be sent, now.
    pub fn send_ask(&self) {
        let inner = self.shared.calls.asks.lock();
        if let Some(now) = inner.now.as_ref()
            && matches!(now.asking.step, AskStep::Waiting | AskStep::ByHand(_))
        {
            now.wish(Wish::Send);
        }
    }

    /// `asking` is on screen, in front of the person: `whole`, or as much of it as there's room
    /// for. Only while all of it is does the time run after which it goes. What isn't how it
    /// stands any more counts for nothing.
    pub fn ask_is_shown(&self, asking: &Asking, whole: bool) {
        let inner = self.shared.calls.asks.lock();
        if let Some(now) = inner.now.as_ref().filter(|now| now.asking == *asking) {
            now.is_shown(match whole {
                true => Shown::Whole,
                false => Shown::InPart,
            });
        }
    }

    /// The person may not see it from now on, as when YAPP isn't in front.
    pub fn ask_is_out_of_sight(&self) {
        if let Some(now) = &self.shared.calls.asks.lock().now {
            now.is_shown(Shown::Not);
        }
    }

    /// Whether a call hears nothing of you because you hold what's held to ask, or haven't said
    /// that you let go. Changes come with [`ClientEvent::AskChanged`].
    pub fn asking_silences_you(&self) -> bool {
        self.shared.calls.asks.takes_your_voice()
    }

    /// What you're asking now. Changes come with [`ClientEvent::AskChanged`].
    pub fn asking(&self) -> Option<Asking> {
        let inner = self.shared.calls.asks.lock();
        inner.now.as_ref().map(|now| now.asking.clone())
    }

    /// Whom you asked last, on this device.
    pub fn asked_last(&self) -> Option<UserId> {
        let kept = self.shared.cache.pref(LAST_PREF).ok().flatten()?;
        kept.parse().ok()
    }

    /// Whom you'd ask next, from now on.
    pub async fn set_asked_last(&self, bot: UserId) -> Result<(), ClientError> {
        let bot = bot.to_string();
        self.shared.cache.set_pref(LAST_PREF, &bot).await?;
        let _ = self.shared.events.send(ClientEvent::AskChanged);
        Ok(())
    }

    /// The key that's held to ask, in the app's own notation, on this device. None until one is
    /// set.
    pub fn ask_key(&self) -> Option<String> {
        let stored = self.shared.cache.pref(KEY_PREF).ok().flatten();
        stored.filter(|key| !key.is_empty())
    }

    /// Set that key, or clear it with `None`.
    pub async fn set_ask_key(&self, key: Option<&str>) -> Result<(), ClientError> {
        let key = key.unwrap_or_default();
        self.shared.cache.set_pref(KEY_PREF, key).await?;
        let _ = self.shared.events.send(ClientEvent::AskChanged);
        Ok(())
    }
}
