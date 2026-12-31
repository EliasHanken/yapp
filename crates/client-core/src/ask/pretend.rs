//! For tests and pictures of the app: your voice in a call that isn't connected to anything.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::runtime::Handle;
use yapp_domain::UserId;

use super::{Asking, Now, Shown, Wish};
use crate::call::{OwnVoice, TakenVoice, Withheld};
use crate::client::{ClientEvent, ClientHandle};
use crate::speech::made_up::{MadeUpSpeech, SOUND_OF_A_WORD};

/// How many of its samples are a second.
const RATE: u32 = 16_000;

/// Your voice, saying what it's told to. Cheap to clone: all clones are the same.
#[derive(Debug, Clone, Default)]
pub struct PretendVoice(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    /// Said and not asked for yet.
    said: Vec<f32>,
    /// How many things keep it from the call.
    withheld: usize,
    /// Which of those that listened does now.
    listens: Option<usize>,
    times: usize,
    silenced: bool,
    /// How many of your words went to the call.
    let_out: usize,
}

impl PretendVoice {
    /// You say so many words. The call hears them, unless your voice is withheld from it.
    pub fn says(&self, words: usize) {
        let mut state = self.lock();
        if state.withheld == 0 {
            state.let_out += words;
        }
        if state.listens.is_some() {
            let sound = std::iter::repeat_n(0.5, words * SOUND_OF_A_WORD);
            state.said.extend(sound);
        }
    }

    /// You may not speak in the call.
    pub fn may_not_speak(&self) {
        self.lock().silenced = true;
    }

    /// The call doesn't hear you.
    pub fn is_withheld(&self) -> bool {
        self.lock().withheld > 0
    }

    /// Something here listens to you.
    pub fn is_listened_to(&self) -> bool {
        self.lock().listens.is_some()
    }

    /// How many of your words the call heard.
    pub fn let_out(&self) -> usize {
        self.lock().let_out
    }

    /// How often something began to listen.
    pub fn times_listened_to(&self) -> usize {
        self.lock().times
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl OwnVoice for PretendVoice {
    fn withhold(&self) -> Arc<dyn Withheld> {
        Arc::new(Kept::of(self))
    }
}

/// The call hears nothing for as long as there is one.
struct Kept(PretendVoice);

impl Kept {
    fn of(voice: &PretendVoice) -> Self {
        voice.lock().withheld += 1;
        Kept(voice.clone())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.0.lock().withheld -= 1;
    }
}

impl Withheld for Kept {
    fn listen(&self) -> Option<Box<dyn TakenVoice>> {
        let number = {
            let mut state = self.0.lock();
            if state.silenced {
                return None;
            }
            state.times += 1;
            state.listens = Some(state.times);
            state.said.clear();
            state.times
        };
        let kept = Kept::of(&self.0);
        Some(Box::new(Taken { number, kept }))
    }
}

struct Taken {
    number: usize,
    kept: Kept,
}

impl TakenVoice for Taken {
    fn said(&mut self, into: &mut Vec<f32>) -> Option<u32> {
        let mut state = self.kept.0.lock();
        if state.listens != Some(self.number) || state.said.is_empty() {
            return None;
        }
        into.append(&mut state.said);
        Some(RATE)
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut state = self.kept.0.lock();
        if state.listens == Some(self.number) {
            state.listens = None;
        }
    }
}

impl ClientHandle {
    /// Text is made of speech by `speech` here, what's asked of it runs on `runtime`, and the
    /// call you're in ([`Self::pretend_in_call`]) has your voice.
    pub fn pretend_speech(&self, speech: MadeUpSpeech, runtime: &Handle) -> PretendVoice {
        let asks = &self.shared.calls.asks;
        let _runs = runtime.enter();
        asks.set_speech(Arc::new(speech), None);
        let voice = PretendVoice::default();
        asks.voice_is(Some(Arc::new(voice.clone())));
        voice
    }

    /// The server shows others that you ask a bot, or not.
    pub fn pretend_server_shows_asking(&self, does: bool) {
        (self.shared.calls.asks.telling.known).store(does, Ordering::Relaxed);
    }

    /// You're asking as `asking` says, or not any more. Nothing listens.
    pub fn pretend_asking(&self, asking: Option<Asking>) {
        let now = asking.map(|asking| Now {
            number: 0,
            asking,
            goes_by_itself: true,
            wish: tokio::sync::watch::channel(Wish::Hold).0,
            shown: tokio::sync::watch::channel(Shown::Not).0,
        });
        self.shared.calls.asks.lock().now = now;
        let _ = self.shared.events.send(ClientEvent::AskChanged);
    }

    /// You hold what's held to ask, or not, and nothing listens.
    pub fn pretend_hold_ask(&self, held: bool) {
        self.shared.calls.asks.hold(held);
    }

    /// You asked `bot` last.
    pub async fn pretend_asked(&self, bot: UserId) -> crate::error::Result<()> {
        self.set_asked_last(bot).await
    }
}
