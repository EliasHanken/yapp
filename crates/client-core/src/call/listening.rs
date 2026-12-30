//! Listening to the sound someone in your call shares without a picture
//! (`voice.listen.v1`, docs/plans/2026-12-26-listen-together.md). Nothing of it is received
//! until you press Listen, and then only while the server says that this person shares one.
//! You listen to one at a time, until that sharing ends: the next is another, to be asked
//! for anew. That you do is said by the driver, before anything is received
//! (`call/driver/listening.rs`).

use time::OffsetDateTime;
use yapp_domain::UserId;
use yapp_protocol::company::OnlySoundDto;

use super::{CallCommand, Calls, company};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// The one sound you asked to listen to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Listening {
    pub(crate) user: UserId,
    /// When it began: theirs from another time is another sound.
    pub(crate) since: OffsetDateTime,
    /// Your stay in which you asked ([`crate::voice::Voices::stay`]): it's over with that.
    pub(crate) stay: u64,
}

impl Listening {
    pub(crate) fn is(self, sound: &OnlySoundDto) -> bool {
        (self.user, self.since) == (sound.user_id, sound.since)
    }
}

impl Calls {
    pub(crate) fn listening(&self) -> Option<Listening> {
        self.lock().listening
    }

    /// Returns whether it changed.
    fn set_listening(&self, to: Option<Listening>) -> bool {
        std::mem::replace(&mut self.lock().listening, to) != to
    }

    /// Stop listening to `to`, unless you listen to another by now. Returns whether you did.
    fn stop_listening_to(&self, to: Listening) -> bool {
        self.lock().listening.take_if(|now| *now == to).is_some()
    }
}

/// You no longer listen to `to`: the sharing ended, or the server says no.
pub(super) fn over(sh: &Shared, to: Listening) {
    if sh.calls.stop_listening_to(to) {
        let _ = sh.events.send(ClientEvent::ShareChanged);
    }
}

impl ClientHandle {
    /// Those in your call who share only sound, yourself included, in the order they began.
    /// Empty where that isn't known. Changes come with [`ClientEvent::VoiceChanged`].
    pub fn only_sounds(&self) -> Vec<OnlySoundDto> {
        company::sounds(&self.shared).unwrap_or_default()
    }

    /// Hear the sound `user` shares now, and nobody else's: everyone in the call reads that
    /// you do. It lasts until they stop, or you do. Nothing happens if they share none, or
    /// you blocked them. How loud it plays is [`Self::share_volume`].
    pub fn listen(&self, user: UserId) {
        let sh = &self.shared;
        if user == sh.user.id || sh.blocks.contains(user) {
            return;
        }
        let stay = sh.voice.stay();
        let sounds = self.only_sounds();
        if let Some(sound) = sounds.iter().find(|sound| sound.user_id == user) {
            self.listen_to(Some(Listening {
                user,
                since: sound.since,
                stay,
            }));
        }
    }

    pub fn stop_listening(&self) {
        self.listen_to(None);
    }

    fn listen_to(&self, to: Option<Listening>) {
        let sh = &self.shared;
        if sh.calls.set_listening(to) {
            sh.calls.command(CallCommand::Follow);
            let _ = sh.events.send(ClientEvent::ShareChanged);
        }
    }

    /// Whose sound you listen to. Changes come with [`ClientEvent::ShareChanged`].
    pub fn listening_to(&self) -> Option<UserId> {
        let to = self.shared.calls.listening()?;
        (to.stay == self.shared.voice.stay()).then_some(to.user)
    }
}
