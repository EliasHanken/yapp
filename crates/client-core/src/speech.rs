//! Text out of speech, on this computer: the port ([`SpeechToText`]) and what goes over it. An app
//! hands an adapter in ([`ClientConfig::speech`](crate::ClientConfig::speech)), such as the one for
//! macOS in `crates/media-livekit`.
//!
//! Whatever is behind it, the sound never leaves the computer. An adapter that can't be sure of
//! that says it isn't there ([`NoSpeech`]), and never does it another way instead. It stores
//! nothing and logs neither the sound nor the words: a [`Words`] prints as how long it is.
//!
//! What it's used for comes from outside: asking a bot aloud ([`crate::ask`]) is the first.

use std::fmt;
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::call::BoxFuture;

#[cfg(any(test, feature = "testing"))]
pub mod made_up;

/// What makes text of speech here.
pub trait SpeechToText: Send + Sync + fmt::Debug {
    /// Whether it could begin now. Never asks the person or the system for anything, and opens
    /// no microphone. It may ask another program of the system, so not on the thread that draws.
    fn readiness(&self) -> Readiness;

    /// Have the system ask the person whether this app may, if it asks and hasn't yet, and wait
    /// for the answer. Only when they chose to in the app.
    fn allow(&self) -> BoxFuture<'static, Result<(), NoSpeech>>;

    /// Begin. What's understood so far comes over `heard`, all of it each time. Everything is
    /// looked at again here, on what then does the work: if it can't be sure to stay on this
    /// computer now, it's refused.
    fn listen(&self, heard: Heard) -> Result<Box<dyn Listening>, NoSpeech>;
}

/// Being listened to. Dropped, it's thrown away: nothing of it is left.
pub trait Listening: Send {
    /// What was said next: mono, from -1 to 1, `rate` of them a second, which may change. Must
    /// not wait. Silence is no reason to stop, however long it is.
    fn hear(&mut self, samples: &[f32], rate: u32);

    /// That was all. What was understood; nothing, if nothing was said.
    fn finish(self: Box<Self>) -> BoxFuture<'static, Result<Words, NoSpeech>>;
}

/// Whether text can be made of speech here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    /// In this language, as the system calls it: "English (United States)".
    Ready { language: String },
    /// The system would ask the person first ([`SpeechToText::allow`]).
    ToAsk,
    /// It can't.
    Not(NoSpeech),
}

/// Why no text is made of speech, as a sentence for the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoSpeech {
    /// Nothing on this system does it without sending the sound away.
    #[error("YAPP can't turn speech into text on this computer yet.")]
    NotHere,
    /// The system can, for none of the person's languages on the computer itself.
    #[error(
        "This Mac can't turn speech into text by itself in any of your languages, and YAPP never \
         sends your voice away for it."
    )]
    NotThisLanguage,
    #[error(
        "YAPP isn't allowed to turn speech into text: turn it on in System Settings, Privacy & \
         Security, Speech Recognition."
    )]
    NotAllowed,
    /// By whoever manages the computer: the person can't change it.
    #[error("Speech recognition isn't allowed on this Mac.")]
    Restricted,
    #[error("Turn on Dictation or Siri in System Settings, so that this Mac makes text of speech.")]
    DictationOff,
    /// Something else went wrong. What, the log says, without a word of what was said.
    #[error("Speech couldn't be turned into text. Try again.")]
    Failed,
}

/// Text made of speech. Private: it prints as how long it is, so it's in no log by accident.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Words(String);

impl Words {
    pub fn new(words: impl Into<String>) -> Self {
        Words(words.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Words {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0.len())
    }
}

/// Where an adapter says what it understood so far, or that it can't go on. From any thread.
#[derive(Clone)]
pub struct Heard(mpsc::UnboundedSender<Result<Words, NoSpeech>>);

impl Heard {
    /// One, and where it all comes out.
    pub fn channel() -> (Heard, mpsc::UnboundedReceiver<Result<Words, NoSpeech>>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Heard(sender), receiver)
    }

    /// All that was understood until now, in place of what was said here before.
    pub fn words(&self, words: Words) {
        let _ = self.0.send(Ok(words));
    }

    /// It's over: what comes from here on isn't understood any more.
    pub fn failed(&self, why: NoSpeech) {
        let _ = self.0.send(Err(why));
    }
}

/// An adapter shared by all there is of a client.
pub type Speech = Arc<dyn SpeechToText>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_print_as_how_long_they_are() {
        let words = Words::new("open the garage door");
        let printed = format!("{words:?} {:?}", Some(&words));
        assert!(!printed.contains("garage"), "{printed}");
        assert!(printed.contains("<20 bytes>"), "{printed}");
    }
}
