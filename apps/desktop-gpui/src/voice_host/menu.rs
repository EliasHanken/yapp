//! What a person's menu offers for someone in voice: Move to…, Disconnect… and Mute for
//! everyone…, or Unmute for everyone. Only what you may do with that person is there.
//! Move to… and the mute open a page of their own in the same menu.

use yapp_domain::ChannelId;
use yapp_protocol::voice_host::VOICE_MUTE_MINUTES;

use super::{Guest, RoomFor, mute_length};
use crate::icons::Icon;
use crate::person_menu::PersonAction;
use crate::ui::menu::{Menu, MenuItem};

/// Something to do with someone in voice, chosen from their menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceAction {
    /// Show the rooms to move them to.
    MoveTo,
    /// Move them to this one.
    Room(ChannelId),
    /// End their place in the room; asks first.
    Disconnect,
    /// Show how long to mute them for everyone.
    Mute,
    /// Mute them for this many minutes.
    MuteFor(u32),
    Unmute,
    /// Back to the menu's first page.
    Back,
}

/// Which rows the menu shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Page {
    #[default]
    Main,
    MoveTo,
    MuteFor,
}

/// The page `action` opens, if it opens one rather than doing something.
pub(crate) fn opens(action: VoiceAction) -> Option<Page> {
    match action {
        VoiceAction::MoveTo => Some(Page::MoveTo),
        VoiceAction::Mute => Some(Page::MuteFor),
        VoiceAction::Back => Some(Page::Main),
        _ => None,
    }
}

/// The rows for `guest` on the menu's first page.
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

/// `action`'s row on the first page.
pub(crate) fn item(action: VoiceAction) -> MenuItem<PersonAction> {
    let row = |glyph, label| MenuItem::new(PersonAction::Voice(action), label).icon(glyph);
    match action {
        VoiceAction::MoveTo => row(Icon::Voice, "Move to").submenu(),
        VoiceAction::Mute => row(Icon::Muted, "Mute for everyone").submenu(),
        VoiceAction::Unmute => row(Icon::Mic, "Unmute for everyone"),
        VoiceAction::Disconnect => row(Icon::LeaveVoice, "Disconnect…").danger(),
        VoiceAction::Back => row(Icon::Previous, "Back"),
        VoiceAction::Room(_) => row(Icon::Voice, "This room"),
        VoiceAction::MuteFor(minutes) => row(Icon::Pending, mute_length(minutes)),
    }
}

/// Move to…: every voice room beside theirs, the ones that can't take `name` saying why.
pub(crate) fn move_page(name: &str, rooms: Vec<RoomFor>) -> Menu<PersonAction> {
    let menu = Menu::new("person-menu", format!("Move {name} to"));
    let rows = rooms.into_iter().map(|room| {
        let action = PersonAction::Voice(VoiceAction::Room(room.channel));
        let row = MenuItem::new(action, room.name).icon(Icon::Voice);
        match room.cant {
            Some(cant) => row.detail(cant.why()).enabled(false),
            None => row,
        }
    });
    rows.fold(menu, Menu::item)
        .separator()
        .item(item(VoiceAction::Back))
}

/// How long to mute `name` for everyone.
pub(crate) fn mute_page(name: &str) -> Menu<PersonAction> {
    let menu = Menu::new("person-menu", format!("Mute {name} for everyone"));
    let lengths = VOICE_MUTE_MINUTES.into_iter().map(VoiceAction::MuteFor);
    lengths
        .map(item)
        .fold(menu, Menu::item)
        .separator()
        .item(item(VoiceAction::Back))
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

    #[test]
    fn move_to_and_the_mute_open_a_page_and_back_returns() {
        assert_eq!(opens(VoiceAction::MoveTo), Some(Page::MoveTo));
        assert_eq!(opens(VoiceAction::Mute), Some(Page::MuteFor));
        assert_eq!(opens(VoiceAction::Back), Some(Page::Main));
        for does in [
            VoiceAction::Room(ChannelId::new()),
            VoiceAction::MuteFor(15),
            VoiceAction::Unmute,
            VoiceAction::Disconnect,
        ] {
            assert_eq!(opens(does), None, "{does:?}");
        }
    }
}
