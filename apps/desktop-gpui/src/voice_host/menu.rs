//! What a person's menu offers for someone in voice: Move to…, Disconnect… and Mute for
//! everyone…, or Unmute for everyone. Only what you may do with that person is there.
//! Move to and the mute have a submenu, of the rooms and of how long.

use yapp_domain::ChannelId;
use yapp_protocol::voice_host::VOICE_MUTE_MINUTES;

use super::{Guest, RoomFor, mute_length};
use crate::icons::Icon;
use crate::person_menu::PersonAction;
use crate::ui::menu::{Menu, MenuItem};

/// Something to do with someone in voice, chosen from their menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceAction {
    /// The rooms to move them to.
    MoveTo,
    /// Move them to this one.
    Room(ChannelId),
    /// End their place in the room; asks first.
    Disconnect,
    /// How long to mute them for everyone.
    Mute,
    /// Mute them for this many minutes.
    MuteFor(u32),
    Unmute,
}

/// The rows for `guest`.
pub(crate) fn voice_actions(guest: &Guest) -> Vec<PersonAction> {
    let mute = match guest.muted {
        true => VoiceAction::Unmute,
        false => VoiceAction::Mute,
    };
    [
        (guest.powers.move_to, VoiceAction::MoveTo),
        (guest.powers.mute, mute),
        (guest.powers.disconnect, VoiceAction::Disconnect),
    ]
    .into_iter()
    .filter_map(|(may, action)| may.then_some(PersonAction::Voice(action)))
    .collect()
}

/// `action`'s row in the menu of `name`, who may be moved to one of `rooms`.
pub(crate) fn item(action: VoiceAction, name: &str, rooms: &[RoomFor]) -> MenuItem<PersonAction> {
    let row = |glyph, label| MenuItem::new(PersonAction::Voice(action), label).icon(glyph);
    match action {
        VoiceAction::MoveTo => row(Icon::Voice, "Move to").submenu(move_menu(name, rooms)),
        VoiceAction::Mute => row(Icon::Muted, "Mute for everyone").submenu(mute_menu(name)),
        VoiceAction::Unmute => row(Icon::Mic, "Unmute for everyone"),
        VoiceAction::Disconnect => row(Icon::LeaveVoice, "Disconnect…").danger(),
        VoiceAction::Room(_) => row(Icon::Voice, "This room"),
        VoiceAction::MuteFor(minutes) => row(Icon::Pending, mute_length(minutes)),
    }
}

/// The voice rooms, the ones that can't take `name` saying why.
fn move_menu(name: &str, rooms: &[RoomFor]) -> Menu<PersonAction> {
    let menu = Menu::new("move-to", format!("Move {name} to"));
    let rows = rooms.iter().map(|room| {
        let action = PersonAction::Voice(VoiceAction::Room(room.channel));
        let row = MenuItem::new(action, room.name.clone()).icon(Icon::Voice);
        match &room.cant {
            Some(cant) => row.detail(cant.why()).enabled(false),
            None => row,
        }
    });
    rows.fold(menu, Menu::item)
}

/// How long to mute `name` for everyone.
fn mute_menu(name: &str) -> Menu<PersonAction> {
    let menu = Menu::new("mute-for", format!("Mute {name} for everyone"));
    let lengths = VOICE_MUTE_MINUTES.into_iter().map(VoiceAction::MuteFor);
    let rows = lengths.map(|length| item(length, name, &[]));
    rows.fold(menu, Menu::item)
}

#[cfg(test)]
mod tests {
    use yapp_client_core::VoicePowers;
    use yapp_domain::UserId;

    use super::*;

    fn offered(powers: VoicePowers, muted: bool) -> Vec<PersonAction> {
        voice_actions(&Guest {
            user: UserId::new(),
            room: ChannelId::new(),
            powers,
            muted,
        })
    }

    #[test]
    fn only_what_you_may_do_is_offered() {
        let all = VoicePowers {
            move_to: true,
            disconnect: true,
            mute: true,
        };
        use PersonAction::Voice;
        assert_eq!(
            offered(all, false),
            [
                Voice(VoiceAction::MoveTo),
                Voice(VoiceAction::Mute),
                Voice(VoiceAction::Disconnect)
            ]
        );
        assert!(offered(all, true).contains(&Voice(VoiceAction::Unmute)));
        assert!(!offered(all, true).contains(&Voice(VoiceAction::Mute)));
        let moves = VoicePowers {
            move_to: true,
            ..VoicePowers::default()
        };
        assert_eq!(offered(moves, false), [Voice(VoiceAction::MoveTo)]);
        assert_eq!(offered(moves, true), [Voice(VoiceAction::MoveTo)]);
    }
}
