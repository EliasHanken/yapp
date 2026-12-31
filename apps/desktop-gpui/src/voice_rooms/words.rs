//! What the page says: what a bot in a room can do and learn, how it stands in each room, and
//! what letting it into a private one gives it.

use yapp_protocol::bot_voice::CantPlay;
use yapp_protocol::http::UserDto;

use super::Room;

/// Under a room's name, for the app `name`: who can come in, or why the bot can't play there.
pub(super) fn about(room: &Room, on: bool, name: &str) -> String {
    let Some(kept) = room.kept else {
        return match (room.limited, room.private) {
            (true, _) => "Only some roles can come in".to_owned(),
            (false, true) => format!("Private. {name} is in this room"),
            (false, false) => "Everyone can come in".to_owned(),
        };
    };
    let why = match kept {
        CantPlay::Private => format!("Private. {name} isn't in this room"),
        CantPlay::Role => {
            format!("Only some roles can join or speak here, and {name} has none of them")
        }
        CantPlay::KeptOut => {
            format!("{name}, or someone who runs it, is kept out of this room or banned")
        }
        CantPlay::Lockdown => {
            format!("The workspace is locked down, and {name} is too new here to come in")
        }
        CantPlay::Unknown if room.others_see_why => {
            return format!("{name} can't play here now. An owner or admin can see why.");
        }
        CantPlay::Unknown => return format!("{name} can't play here now"),
    };
    match on {
        true => format!("{why}, so it plays nothing here"),
        false => why,
    }
}

/// What `name` gets with `scopes` once it's let into a private room, and what it still can't.
/// Whoever asks reads this before saying yes, so it leaves out nothing it gets, and says
/// whether they could take it out of `room` again.
pub(super) fn lets_it(name: &str, scopes: &[String], room: &Room) -> String {
    let has = |scope: &str| scopes.iter().any(|s| s == scope);
    let reads = has("messages:read");
    let gets = [
        (true, "see who's in the call there and when they talk"),
        (has("commands"), "get the commands people write to it there"),
        (reads, "read the messages there"),
        (has("messages:write"), "write messages there"),
        (has("reactions:write"), "react to messages there"),
        (has("widgets"), "show panels and widgets there"),
        (
            has("widgets") || has("commands"),
            "see who presses its buttons",
        ),
    ];
    let gets: Vec<&str> = (gets.into_iter())
        .filter_map(|(gets, what)| gets.then_some(what))
        .collect();
    let gets = match gets.as_slice() {
        [all @ .., last] if !all.is_empty() => format!("{} and {last}", all.join(", ")),
        only => only.concat(),
    };
    let cannot = match (reads, has("commands")) {
        (true, _) => "",
        (false, true) => " It can't read other messages.",
        (false, false) => " It can't read messages.",
    };
    let stays = match room.you_take_out {
        true => format!(
            "It stays in the room, also when you turn this off, until someone takes it out \
             under “People in #{}”.",
            room.name
        ),
        false => "It stays in the room, also when you turn this off. You can't take it out again \
                  yourself, short of uninstalling it: ask someone who manages channels."
            .to_owned(),
    };
    format!("{name} could then {gets}.{cannot} {stays}")
}

/// Above it all: `holder` has the token of the bot `name`, and isn't in the workspace any more.
pub(super) fn holder_gone(name: &str, holder: &UserDto) -> String {
    format!(
        "{} (@{}) holds {name}'s token, and isn't in this workspace any more. They can still use \
         {name} with it, until it gets a new token.",
        holder.display_name, holder.username
    )
}

/// The button for a new token of the bot `name`, for a screen reader.
pub(super) fn new_token(name: &str) -> String {
    format!("New token for {name}…")
}

/// While you're timed out, until `end` on this computer's clock.
pub(super) fn timed_out(end: &str) -> String {
    format!("You're timed out until {end}. You can look, but not change anything here.")
}

/// `room` couldn't be turned `on` (or off), and `why`.
pub(super) fn not_turned(name: &str, room: &str, on: bool, why: &str) -> String {
    match on {
        true => format!("Couldn't turn on {room}. {why}"),
        false => format!("Couldn't turn off {room}, so {name} may still play there. {why}"),
    }
}

/// Whether `room` was turned on got lost on the way, and `why`.
pub(super) fn maybe_on(name: &str, room: &str, why: &str) -> String {
    format!("{room} may be on, so {name} may play there. {why}")
}

pub(super) fn not_let_in(name: &str, room: &str, why: &str) -> String {
    format!("Couldn't let {name} into {room}. {why}")
}

#[cfg(test)]
mod tests {
    use yapp_domain::ChannelId;

    use super::*;

    fn room(private: bool, limited: bool, kept: Option<CantPlay>) -> Room {
        Room {
            id: ChannelId::new(),
            name: "Lounge".into(),
            private,
            limited,
            allowed: false,
            kept,
            others_see_why: false,
            you_take_out: true,
        }
    }

    #[test]
    fn a_room_it_can_play_in_says_who_can_come_in() {
        let says = |private, limited| about(&room(private, limited, None), true, "Music");
        assert_eq!(says(false, false), "Everyone can come in");
        assert_eq!(says(true, false), "Private. Music is in this room");
        assert_eq!(says(false, true), "Only some roles can come in");
    }

    #[test]
    fn each_reason_it_cant_play_has_words_of_its_own() {
        let says = |kept, on| about(&room(true, false, Some(kept)), on, "Music");
        let reasons = [
            (CantPlay::Private, "Private. Music isn't in this room"),
            (
                CantPlay::Role,
                "Only some roles can join or speak here, and Music has none of them",
            ),
            (
                CantPlay::KeptOut,
                "Music, or someone who runs it, is kept out of this room or banned",
            ),
            (
                CantPlay::Lockdown,
                "The workspace is locked down, and Music is too new here to come in",
            ),
        ];
        for (kept, why) in reasons {
            assert_eq!(says(kept, false), why);
            assert_eq!(says(kept, true), format!("{why}, so it plays nothing here"));
        }
        assert_eq!(says(CantPlay::Unknown, true), "Music can't play here now");
        let mut unsaid = room(true, false, Some(CantPlay::Unknown));
        unsaid.others_see_why = true;
        let elsewhere = "Music can't play here now. An owner or admin can see why.";
        assert_eq!(about(&unsaid, true, "Music"), elsewhere);
    }

    #[test]
    fn letting_it_in_says_all_it_gets_by_its_scopes() {
        let says = |scopes: &[&str]| {
            let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
            lets_it("Music", &scopes, &room(true, false, None))
        };
        let music = says(&["voice:speak", "commands"]);
        assert!(music.starts_with(
            "Music could then see who's in the call there and when they talk, get the \
             commands people write to it there and see who presses its buttons. It can't read \
             other messages."
        ));
        let reads = says(&["voice:speak", "messages:read"]);
        assert!(reads.contains("and read the messages there.") && !reads.contains("can't read"));
        assert!(says(&["voice:speak"]).contains("It can't read messages."));
        assert!(says(&["messages:write"]).contains("and write messages there."));
        assert!(says(&["reactions:write"]).contains("and react to messages there."));
        let shows = ", show panels and widgets there and see who presses its buttons.";
        assert!(says(&["widgets"]).contains(shows));
    }

    #[test]
    fn letting_it_in_says_whether_you_can_take_it_out_again() {
        let mut lounge = room(true, false, Some(CantPlay::Private));
        let yours = lets_it("Music", &[], &lounge);
        assert!(yours.ends_with("until someone takes it out under “People in #Lounge”."));
        lounge.you_take_out = false;
        let not_yours = lets_it("Music", &[], &lounge);
        assert!(not_yours.ends_with(
            "You can't take it out again yourself, short of uninstalling it: ask someone who \
             manages channels."
        ));
    }
}
