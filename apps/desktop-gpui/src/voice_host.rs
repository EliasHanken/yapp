//! Hosting voice from the sidebar's voice lists and a person's menu (`voice.host.v1`):
//! moving someone to another room, by dragging or from their menu ([`dragging`],
//! `crate::person_menu`), disconnecting them and muting them for everyone ([`acting`]).
//! Which rooms can take someone, and the words, are here, without drawing. Being moved
//! yourself is `crate::moved`.
//!
//! Only what you may do is offered; the server checks it all again.

mod acting;
mod dragging;
mod menu;
mod room_members;

pub(crate) use dragging::{Carried, PersonDrag, PersonDragging, far, landing_words};
pub(crate) use menu::{VoiceAction, item, send_out, voice_actions};
pub(crate) use room_members::RoomMembers;

use yapp_client_core::HeldBack;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::voice_host::{HeldBackBy, MoveOutcome};

/// Why someone can't be moved to a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CantTake {
    /// They're in it.
    AlreadyHere,
    Full,
    /// It's private, and they aren't among its people.
    NotAMember,
    /// Only some may join it, and you, who would go there, aren't one of them.
    NotYou,
}

impl CantTake {
    /// In a word or three, beside the room.
    pub(crate) fn why(self) -> &'static str {
        match self {
            CantTake::AlreadyHere => "Already here",
            CantTake::Full => "Full",
            CantTake::NotAMember => "They can't join",
            CantTake::NotYou => "You can't join",
        }
    }
}

/// A voice room as somewhere to move someone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoomFor {
    pub channel: ChannelId,
    pub name: String,
    pub cant: Option<CantTake>,
}

/// Why `room`, with `inside` people in it, can't take someone who's in `from`; `member`
/// says whether they may see it, if that's known.
pub(crate) fn cant_take(
    room: ChannelId,
    from: ChannelId,
    inside: usize,
    member: Option<bool>,
) -> Option<CantTake> {
    if room == from {
        Some(CantTake::AlreadyHere)
    } else if member == Some(false) {
        Some(CantTake::NotAMember)
    } else if inside >= yapp_domain::MAX_VOICE_PARTICIPANTS {
        Some(CantTake::Full)
    } else {
        None
    }
}

/// What became of moving `name` to `room`, for a toast.
pub(crate) fn moved_line(name: &str, room: &str, outcome: MoveOutcome) -> String {
    match outcome {
        MoveOutcome::Moved => format!("{name} is in {room} now"),
        MoveOutcome::NotThere => format!("{name} left before you moved them"),
        MoveOutcome::CannotJoin => format!("{name} can't join {room}"),
        MoveOutcome::RoomFull => format!("{room} is full"),
        MoveOutcome::AboveYou => format!("Your role doesn't let you move {name}"),
        MoveOutcome::Reconnecting => format!("{name} is reconnecting. Try again in a moment"),
        MoveOutcome::AppTooOld => {
            format!("{name}'s app needs an update before you can move them")
        }
        MoveOutcome::TooOften => format!("{name} was just moved a few times. Give it a minute"),
        MoveOutcome::Unknown => format!("{name} couldn't be moved"),
    }
}

/// What became of sending the bot `name` out of `room`, for a toast: whether it still was there.
pub(crate) fn sent_out_line(name: &str, room: &str, was_there: bool) -> String {
    match was_there {
        true => format!("Sent {name} out of {room}. It stays out for 10 minutes."),
        false => format!("{name} had already left {room}"),
    }
}

/// How long a mute for everyone lasts, as its menu and its toast say it.
pub(crate) fn mute_length(minutes: u32) -> &'static str {
    match minutes {
        15 => "15 minutes",
        60 => "1 hour",
        _ => "1 day",
    }
}

/// Why nobody can hear you, as the voice bar says it: a heading, and what it means.
/// `until` is when it's over, as you'd read it. `None` for rules you haven't agreed to,
/// which have their own note there.
pub(crate) fn held_back_lines(
    by: HeldBackBy,
    until: Option<&str>,
) -> Option<(&'static str, String)> {
    let heading = match by {
        HeldBackBy::Mute => "Muted by a moderator",
        HeldBackBy::TimeOut => "You're timed out",
        HeldBackBy::Lockdown => "Only listening for now",
        HeldBackBy::Rules => return None,
        HeldBackBy::Limited => "Only listening here",
        HeldBackBy::Unknown => "You can't speak here now",
    };
    let detail = match (by, until) {
        (HeldBackBy::Lockdown, _) => {
            "You joined just before a lockdown. You can speak once it's lifted.".to_owned()
        }
        (HeldBackBy::Limited, _) => "Only some roles may speak in this channel.".to_owned(),
        (_, Some(until)) => format!("Until {until}. Unmuting won't work before then."),
        (_, None) => "Unmuting won't work for now.".to_owned(),
    };
    Some((heading, detail))
}

/// [`held_back_lines`] of `held`, at the time it is here.
pub(crate) fn held_back(held: HeldBack) -> Option<(&'static str, String)> {
    let wall = |at| crate::local_time::wall_clock(at);
    let until = (held.until)
        .map(|until| yapp_domain::when::describe(wall(until), crate::local_time::now()))
        // The time alone does for today.
        .map(|until| match until.strip_prefix("today ") {
            Some(time) => time.to_owned(),
            None => until,
        });
    held_back_lines(held.by, until.as_deref())
}

/// Someone in a voice room whom you may do something with there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Guest {
    pub user: UserId,
    pub room: ChannelId,
    pub powers: yapp_client_core::VoicePowers,
    /// A moderator muted them for everyone.
    pub muted: bool,
    /// A bot that plays there, without a seat: it can only be sent out.
    pub bot: bool,
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_takes_someone_unless_they_are_in_it_it_is_full_or_not_theirs() {
        let (here, there) = (ChannelId::new(), ChannelId::new());
        let full = yapp_domain::MAX_VOICE_PARTICIPANTS;
        assert_eq!(cant_take(there, here, 3, Some(true)), None);
        assert_eq!(cant_take(there, here, 3, None), None, "the server knows");
        assert_eq!(
            cant_take(here, here, 1, Some(true)),
            Some(CantTake::AlreadyHere)
        );
        assert_eq!(cant_take(there, here, full, None), Some(CantTake::Full));
        assert_eq!(
            cant_take(there, here, full, Some(false)),
            Some(CantTake::NotAMember),
            "room for them wouldn't help"
        );
    }

    #[test]
    fn every_outcome_names_the_person_or_the_room() {
        let line = |outcome| moved_line("Kim", "Studio", outcome);
        assert_eq!(line(MoveOutcome::Moved), "Kim is in Studio now");
        assert_eq!(line(MoveOutcome::RoomFull), "Studio is full");
        assert_eq!(
            line(MoveOutcome::AppTooOld),
            "Kim's app needs an update before you can move them"
        );
        for outcome in [
            MoveOutcome::NotThere,
            MoveOutcome::CannotJoin,
            MoveOutcome::AboveYou,
            MoveOutcome::Reconnecting,
            MoveOutcome::TooOften,
            MoveOutcome::Unknown,
        ] {
            assert!(line(outcome).contains("Kim"), "{outcome:?}");
        }
    }

    #[test]
    fn a_bot_sent_out_stays_out_and_one_that_left_had_left() {
        assert_eq!(
            sent_out_line("Music", "lounge", true),
            "Sent Music out of lounge. It stays out for 10 minutes."
        );
        assert_eq!(
            sent_out_line("Music", "lounge", false),
            "Music had already left lounge"
        );
    }

    #[test]
    fn a_mute_says_who_did_it_until_when_and_that_unmuting_wont_work() {
        let (heading, detail) = held_back_lines(HeldBackBy::Mute, Some("17:00")).unwrap();
        assert_eq!(heading, "Muted by a moderator");
        assert_eq!(detail, "Until 17:00. Unmuting won't work before then.");
        let (_, detail) = held_back_lines(HeldBackBy::Unknown, None).unwrap();
        assert_eq!(detail, "Unmuting won't work for now.");
        assert_eq!(held_back_lines(HeldBackBy::Rules, None), None);
    }

    #[test]
    fn each_length_the_server_takes_has_its_words() {
        let words: Vec<_> = yapp_protocol::voice_host::VOICE_MUTE_MINUTES
            .into_iter()
            .map(mute_length)
            .collect();
        assert_eq!(words, ["15 minutes", "1 hour", "1 day"]);
    }
}
