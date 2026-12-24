//! A bell on a voice room: tell me when someone's here. Which rooms have one is kept on
//! this device alone, so nobody can see it, the server included. Deciding when one rings is
//! the app's, from who the server says is in voice ([`ClientHandle::voice_heard`]).

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use yapp_domain::ChannelId;

use crate::client::{ClientEvent, ClientHandle};
use crate::error::{ClientError, Result};

const KEY: &str = "room_bells";

/// The rooms with a bell, once they've been read: they're asked for with every draw.
#[derive(Default)]
pub(crate) struct RoomBells(Mutex<Option<BTreeSet<ChannelId>>>);

impl RoomBells {
    fn lock(&self) -> MutexGuard<'_, Option<BTreeSet<ChannelId>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// As stored; anything unreadable is none.
fn parse(stored: Option<&str>) -> BTreeSet<ChannelId> {
    stored
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default()
}

impl ClientHandle {
    /// The voice rooms you have a bell on, on this device. Some may be gone, or closed to
    /// you for now.
    pub fn room_bells(&self) -> BTreeSet<ChannelId> {
        let mut held = self.shared.room_bells.lock();
        held.get_or_insert_with(|| self.stored_room_bells()).clone()
    }

    pub fn has_room_bell(&self, room: ChannelId) -> bool {
        let mut held = self.shared.room_bells.lock();
        held.get_or_insert_with(|| self.stored_room_bells())
            .contains(&room)
    }

    fn stored_room_bells(&self) -> BTreeSet<ChannelId> {
        parse(self.shared.cache.pref(KEY).ok().flatten().as_deref())
    }

    /// Put a bell on `room`, or take it off. [`ClientEvent::RoomBellsChanged`] follows.
    pub fn set_room_bell(&self, room: ChannelId, on: bool) -> Result<()> {
        // Held until it's on its way to disk, so two changes are kept in their order.
        let mut held = self.shared.room_bells.lock();
        let bells = held.get_or_insert_with(|| self.stored_room_bells());
        match on {
            true => bells.insert(room),
            false => bells.remove(&room),
        };
        let json = serde_json::to_string(bells).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        // Whether or not it could be kept, it holds until you quit.
        let kept = self.shared.cache.queue_pref(KEY, &json);
        drop(held);
        let _ = self.shared.events.send(ClientEvent::RoomBellsChanged);
        kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_stored_comes_back_and_garbage_is_no_bells() {
        let bells = BTreeSet::from([ChannelId::new(), ChannelId::new()]);
        let json = serde_json::to_string(&bells).unwrap();
        assert_eq!(parse(Some(&json)), bells);
        assert!(parse(None).is_empty() && parse(Some("{}")).is_empty());
    }
}
