//! Where someone is who doesn't come to your call, as far as you can see it anyway: from the
//! status they show you and the seats in rooms you can read, and nothing else. The server is
//! asked nothing for it and tells nothing more: someone invisible, or with a block between
//! you, shows as offline here as everywhere, and of a call you can't see there's no word.

use yapp_domain::{ChannelId, Status, UserId};

use crate::client::ClientHandle;

/// Why someone may not come to a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elsewhere {
    /// They show as offline.
    Offline,
    /// They sit in another room whose people you see.
    InAnotherCall,
}

impl ClientHandle {
    /// Where `user` shows to be instead of in the call in `call`; none if they're in it, or
    /// if nothing you can see says. Nor while this device doesn't know
    /// ([`Self::voice_known`]): then everyone would seem to be offline.
    pub fn elsewhere(&self, user: UserId, call: ChannelId) -> Option<Elsewhere> {
        if !self.voice_known() {
            return None;
        }
        match self.voice_channel_of(user) {
            Some(room) => (room != call).then_some(Elsewhere::InAnotherCall),
            None => (self.status_of(user) == Status::Offline).then_some(Elsewhere::Offline),
        }
    }
}
