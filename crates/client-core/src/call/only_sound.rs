//! Your own sharing of only a program's sound (`voice.listen.v1`,
//! docs/plans/2026-12-26-listen-together.md). It lives as a screen share does: until you stop
//! it, leave, move or lose the call for good, or the program closes, and it never starts
//! again by itself. The server is told first, and nothing is captured if it says no
//! (`call/driver/only_sound.rs`).

use std::fmt;

use time::OffsetDateTime;
use tokio::sync::oneshot;
use yapp_domain::{
    ChannelId, ChannelUse, MAX_PROGRAM_NAME_CHARS, ProgramName, without_hidden_characters,
};
use yapp_protocol::company::{OnlySoundDto, OnlySoundGoingOn};

use super::{CallCommand, Calls, CaptureEnd, ShareError, ShareStop};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// A program whose sound this device can share, as its engine knows it.
#[derive(Clone, PartialEq, Eq)]
pub struct ProgramSound {
    /// The engine's own number for it.
    pub id: u64,
    /// Its name, which others read; never a window's title.
    pub name: Option<String>,
}

impl ProgramSound {
    /// The program `id` under the `name` its system gives it, made one the server takes, or
    /// `None` if nothing is left of it.
    pub fn new(id: u64, name: &str) -> Self {
        let taken = |name: &str| Some(ProgramName::parse(name).ok()?.as_str().to_owned());
        let made = || {
            let seen = without_hidden_characters(name);
            let start = seen.trim().chars().take(MAX_PROGRAM_NAME_CHARS);
            taken(&start.collect::<String>())
        };
        let name = taken(name).or_else(made);
        ProgramSound { id, name }
    }
}

/// What someone plays is theirs: not for a log.
impl fmt::Debug for ProgramSound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgramSound").finish_non_exhaustive()
    }
}

/// Whether this device can share the sound of one program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnlySoundSupport {
    Here,
    /// Not on this system, because of this, to tell the person.
    NotHere(String),
}

/// Why the others hear nothing of a sound that is captured, as far as the system lets us
/// tell; or that they do though you don't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unheard {
    /// This computer's own sound is off, and nothing of the program's comes (macOS).
    OutputOff,
    /// This computer's own sound is off, and the program's comes all the same: you hear
    /// nothing, and the others do.
    OnlyByYou,
    /// The program plays and the computer's sound is on, yet nothing has come so far. Most
    /// likely the person, or whoever runs their computer, doesn't allow this app to record
    /// sound: macOS doesn't say so, and lets it change in System Settings alone. On Windows it
    /// was so with a Bluetooth headset. The program may play silence too, so this is a guess.
    NothingComes,
}

/// The sound you share without a picture, as this device carries it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum OnlySound {
    #[default]
    Off,
    Stopped(ShareStop),
    /// The server is asked, or capture is starting; nothing is sent yet.
    Starting(ProgramSound),
    On {
        of: ProgramSound,
        /// You may not speak now (muted for everyone), so nothing of it is sent. It goes on
        /// by itself once you may.
        silenced: bool,
        /// It's captured, but there is nothing to hear.
        unheard: Option<Unheard>,
    },
}

impl OnlySound {
    /// What is captured or about to be, if anything.
    pub fn of(&self) -> Option<&ProgramSound> {
        match self {
            OnlySound::Starting(of) | OnlySound::On { of, .. } => Some(of),
            OnlySound::Off | OnlySound::Stopped(_) => None,
        }
    }
}

/// How the sound you share without a picture goes, from the engine
/// ([`super::Call::share_only_sound`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnlySoundNews {
    /// It's sent, or can't be now as you may not speak.
    Silenced(bool),
    /// Why there is nothing to hear of what's captured, or `None`: there may be. Said when it
    /// changes, from `None` on.
    Unheard(Option<Unheard>),
    /// It ended by itself.
    Ended(CaptureEnd),
}

/// Asks the driver for it, with who waits for the outcome.
pub(crate) struct OnlySoundAsk {
    pub(crate) of: ProgramSound,
    /// The call it's for, and no other.
    pub(crate) room: ChannelId,
    pub(crate) reply: oneshot::Sender<Result<(), ShareError>>,
}

impl Calls {
    pub(crate) fn only_sound(&self) -> OnlySound {
        self.lock().only_sound.clone()
    }

    /// The server says since when you share one, or that you don't.
    pub(super) fn only_sound_seen(&self, yours: Option<&OnlySoundDto>) {
        self.lock().only_sound_since = yours.map(|sound| sound.since);
    }

    /// Yours as others saw it last, if it's on still: a restarted server hears of it so.
    pub(crate) fn only_sound_going_on(&self) -> Option<OnlySoundGoingOn> {
        let inner = self.lock();
        let OnlySound::On { of, .. } = &inner.only_sound else {
            return None;
        };
        let since: OffsetDateTime = inner.only_sound_since?;
        Some(OnlySoundGoingOn {
            from: of.name.clone(),
            since,
        })
    }
}

/// Yours is `now`.
pub(super) fn set(sh: &Shared, now: OnlySound) {
    let before = std::mem::replace(&mut sh.calls.lock().only_sound, now.clone());
    if before != now {
        let _ = sh.events.send(ClientEvent::ShareChanged);
    }
}

impl ClientHandle {
    /// Share the sound of `of` into your call in `room` on this device, without a picture, in
    /// place of what you shared so before. In another call by now, it's refused
    /// ([`ShareError::OtherCall`]). One person has one sound: that of your screen share stops.
    /// Done once it's sent; everyone in the call then sees it and may listen. It stops when
    /// you stop it, leave or move, the call drops, or the program closes: see
    /// [`Self::only_sound`].
    ///
    /// Asked for when this is called, not once the future is awaited, so that
    /// [`Self::stop_only_sound`] called next always comes after it.
    pub fn share_only_sound(
        &self,
        of: ProgramSound,
        room: ChannelId,
    ) -> impl Future<Output = Result<(), ShareError>> + Send + use<> {
        let asked = self.ask_for_only_sound(of, room);
        async move { asked?.await.unwrap_or(Err(ShareError::Stopped)) }
    }

    fn ask_for_only_sound(
        &self,
        of: ProgramSound,
        room: ChannelId,
    ) -> Result<oneshot::Receiver<Result<(), ShareError>>, ShareError> {
        (self.ensure_not_trying_out()).map_err(|_| ShareError::TryingOut)?;
        if self.voice_here().is_some_and(|here| here != room) {
            return Err(ShareError::OtherCall);
        }
        if !self.may_here(ChannelUse::Share) || !self.may_here(ChannelUse::Speak) {
            return Err(ShareError::NotAllowed);
        }
        if !self.can_share_only_sound() {
            return Err(ShareError::Failed("this server needs an update".into()));
        }
        if let OnlySoundSupport::NotHere(why) = self.only_sound_support() {
            return Err(ShareError::Failed(why));
        }
        let (reply, answer) = oneshot::channel();
        let ask = CallCommand::OnlySoundOn(OnlySoundAsk { of, room, reply });
        if !self.shared.calls.command(ask) {
            return Err(ShareError::Failed("this app can't share sound".into()));
        }
        Ok(answer)
    }

    /// Whether this device can share the sound of one program (from the app's call engine;
    /// without one, it can't). Quick: no program is looked at.
    pub fn only_sound_support(&self) -> OnlySoundSupport {
        match self.shared.calls.engine() {
            Some(engine) => engine.only_sound_support(),
            None => OnlySoundSupport::NotHere("This app can't share sound.".into()),
        }
    }

    /// The programs that play a sound now, to pick one from for [`Self::share_only_sound`].
    /// Looked for each time this is called and never else, so only when the person opens the
    /// list. It stays on this device.
    pub async fn program_sounds(&self) -> Result<Vec<ProgramSound>, ShareError> {
        if let OnlySoundSupport::NotHere(why) = self.only_sound_support() {
            return Err(ShareError::Failed(why));
        }
        let Some(engine) = self.shared.calls.engine().cloned() else {
            return Ok(Vec::new());
        };
        (engine.program_sounds().await).map_err(|e| ShareError::Failed(e.to_string()))
    }

    /// Whether the server lets people share only sound and listen, as of the last connection.
    pub fn can_share_only_sound(&self) -> bool {
        self.shared.calls.company.server_has_sounds()
    }

    /// Stop sharing it, or take back asking for it; fine if you did neither.
    pub fn stop_only_sound(&self) {
        self.shared.calls.command(CallCommand::OnlySoundOff);
    }

    /// Your own on this device: off (and why the last one stopped), starting, or on. Changes
    /// come with [`ClientEvent::ShareChanged`].
    pub fn only_sound(&self) -> OnlySound {
        self.shared.calls.only_sound()
    }

    /// The sound you share without a picture is `now`, for an app's tests.
    #[cfg(feature = "testing")]
    pub fn pretend_only_sound(&self, now: OnlySound) {
        set(&self.shared, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_named_so_that_the_server_takes_it() {
        let long = "Player ".repeat(20);
        for (says, named) in [
            ("Player", Some("Player")),
            ("  Player\n", Some("Player")),
            ("Pla\u{202e}yer\u{7}", Some("Player")),
            ("\u{200b} \n", None),
            ("", None),
        ] {
            assert_eq!(
                ProgramSound::new(1, says).name.as_deref(),
                named,
                "{says:?}"
            );
        }
        let cut = ProgramSound::new(1, &long).name.unwrap();
        assert!(long.starts_with(&cut) && cut.chars().count() >= 59, "{cut}");
        assert!(ProgramName::parse(&cut).is_ok());
    }
}
