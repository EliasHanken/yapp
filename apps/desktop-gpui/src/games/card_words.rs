//! What the card on a message that asks people to a game says, and what can be pressed on it:
//! words alone, made from how it stands ([`CardNow`]).

use yapp_client_core::play_cards::{CardNow, CardState};

use super::showing::shortened;
use crate::room_row::all_of;

/// Who's in it, by name.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Who {
    /// Whoever asked; `None`: you did.
    pub asker: Option<String>,
    /// Who sits there besides you, the first to sit down first.
    pub players: Vec<String>,
}

/// What's under the words: one of these, as high as any other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Foot {
    Play,
    /// Play was pressed, and the game is on its way.
    OnItsWay,
    /// Your board is here: bring it to the front.
    Show,
    /// It's done: ask people again.
    Again,
    /// Why there's nothing to press.
    Says(String),
}

/// You and this device, as far as the card goes.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Yours {
    /// The game you sit at there is this device's.
    pub here: bool,
    /// This device follows Play on this card, and has no place yet.
    pub pressed: bool,
    /// Why you couldn't play it, if that's so.
    pub cannot: Option<String>,
    /// You could ask again.
    pub may_ask: bool,
}

const ELSEWHERE: &str = "You play it on another of your devices.";
const FULL: &str = "No place is free.";

/// `now` in one line. `until`: when it's too late to say yes; `places`: how many can play.
pub(super) fn line(now: &CardNow, who: &Who, until: &str, places: Option<u8>) -> String {
    let asker = who.asker.as_deref().map(shortened);
    match now.state {
        CardState::Waits => match asker {
            Some(asker) => format!("{asker} is waiting for somebody · open until {until}"),
            None => format!("You're waiting for somebody · open until {until}"),
        },
        CardState::AskerLeft => {
            let left = match &asker {
                Some(asker) => format!("{asker} isn't at the board now"),
                None => "You aren't at the board now".to_owned(),
            };
            match sitting(now, who) {
                Some(waits) => format!("{left}, and {}", waits.waiting()),
                None => format!("{left} · open until {until}"),
            }
        }
        CardState::Plays | CardState::Full => {
            let playing = match sitting(now, who) {
                Some(sitting) => sitting.playing(),
                None => "Being played".to_owned(),
            };
            let free = places.map(|all| usize::from(all).saturating_sub(count(now)));
            match free {
                Some(1) => format!("{playing} · room for 1 more"),
                Some(free) if free > 1 => format!("{playing} · room for {free} more"),
                _ => playing,
            }
        }
        CardState::Over => "It's over.".to_owned(),
        CardState::TooLate => format!("Too late: it was open until {until}."),
        CardState::Unknown => "Who's there shows once you're connected.".to_owned(),
    }
}

/// The same beside the game's name, once it's done and the card is one line.
/// `began`: somebody else had come, so it's over unless they sit there still.
pub(super) fn done(state: CardState, began: bool) -> Option<&'static str> {
    match state {
        CardState::Unknown if began => Some("not connected"),
        CardState::Over => Some("it's over"),
        CardState::TooLate => Some("it's too late"),
        _ => None,
    }
}

/// What can be pressed.
pub(super) fn foot(now: &CardNow, yours: &Yours) -> Foot {
    if yours.pressed && now.state != CardState::Unknown {
        return Foot::OnItsWay;
    }
    if now.you {
        return match yours.here {
            true => Foot::Show,
            false => Foot::Says(ELSEWHERE.to_owned()),
        };
    }
    match (now.state, &yours.cannot) {
        // Wherever a place would be free, and where one was: a button that can't come back.
        (state, Some(why)) if state.has_a_place() => Foot::Says(why.clone()),
        (state, None) if state.has_a_place() => Foot::Play,
        (CardState::Full, _) => Foot::Says(FULL.to_owned()),
        (CardState::Over | CardState::TooLate | CardState::Unknown, Some(why)) => {
            Foot::Says(why.clone())
        }
        (CardState::Over | CardState::TooLate, None) if yours.may_ask => Foot::Again,
        _ => Foot::Says(String::new()),
    }
}

/// How many sit there.
fn count(now: &CardNow) -> usize {
    now.players.len() + now.others
}

/// Everyone who sits at the table, in words.
struct Sitting {
    names: String,
    /// One person, and it isn't you.
    one: bool,
    you: bool,
}

impl Sitting {
    fn are(&self) -> &'static str {
        match self.one {
            true => "is",
            false => "are",
        }
    }

    fn playing(&self) -> String {
        format!("{} {} playing", self.names, self.are())
    }

    /// In the middle of a sentence.
    fn waiting(&self) -> String {
        match self.names.strip_prefix("You").filter(|_| self.you) {
            Some(rest) => format!("you{rest} are waiting"),
            None => format!("{} {} waiting", self.names, self.are()),
        }
    }
}

/// `None`: nobody sits there.
fn sitting(now: &CardNow, who: &Who) -> Option<Sitting> {
    let mut names: Vec<String> = (now.you.then(|| "You".to_owned()).into_iter())
        .chain(who.players.iter().map(|name| shortened(name)))
        .collect();
    match now.others {
        0 => {}
        1 => names.push("1 other".to_owned()),
        more => names.push(format!("{more} others")),
    }
    let one = count(now) == 1 && !now.you;
    (!names.is_empty()).then(|| Sitting {
        names: all_of(&names),
        one,
        you: now.you,
    })
}

/// How many play `places`, beside a game's name: nothing where only one does.
pub(super) fn for_how_many(places: Option<u8>) -> Option<String> {
    match places {
        None => Some("A board each".to_owned()),
        Some(0 | 1) => None,
        Some(2) => Some("For two".to_owned()),
        Some(most) => Some(format!("For up to {most}")),
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::UserId;

    use super::*;

    /// `names` sit there, "You" among them if you do, and `others` nobody names.
    fn said(
        state: CardState,
        asker: Option<&str>,
        names: &[&str],
        others: usize,
        places: Option<u8>,
    ) -> String {
        let players: Vec<String> = (names.iter())
            .filter(|n| **n != "You")
            .map(|n| (*n).to_owned())
            .collect();
        let now = CardNow {
            state,
            began: true,
            players: names.iter().map(|_| UserId::new()).collect(),
            others,
            you: names.contains(&"You"),
        };
        let who = Who {
            asker: asker.map(str::to_owned),
            players,
        };
        line(&now, &who, "20:15", places)
    }

    #[test]
    fn it_says_how_it_stands_in_one_line() {
        use CardState::*;
        let two = Some(2);
        for (says, now) in [
            (
                "Ada is waiting for somebody · open until 20:15",
                said(Waits, Some("Ada"), &["Ada"], 0, two),
            ),
            (
                "You're waiting for somebody · open until 20:15",
                said(Waits, None, &["You"], 0, two),
            ),
            (
                "Ada isn't at the board now · open until 20:15",
                said(AskerLeft, Some("Ada"), &[], 0, two),
            ),
            (
                "Ada isn't at the board now, and Bo is waiting",
                said(AskerLeft, Some("Ada"), &["Bo"], 0, two),
            ),
            (
                "Ada isn't at the board now, and you are waiting",
                said(AskerLeft, Some("Ada"), &["You"], 0, two),
            ),
            (
                "Ada and Bo are playing",
                said(Full, Some("Ada"), &["Ada", "Bo"], 0, two),
            ),
            (
                "You and Bo are playing",
                said(Full, None, &["You", "Bo"], 0, two),
            ),
            (
                "Ada is playing · room for 1 more",
                said(Plays, Some("Ada"), &["Ada"], 0, two),
            ),
            (
                "Ada and 1 other are playing · room for 2 more",
                said(Plays, Some("Ada"), &["Ada"], 1, Some(4)),
            ),
            (
                "Ada and Bo are playing",
                said(Plays, Some("Ada"), &["Ada", "Bo"], 0, None),
            ),
            ("It's over.", said(Over, Some("Ada"), &[], 0, two)),
            (
                "Too late: it was open until 20:15.",
                said(TooLate, Some("Ada"), &[], 0, two),
            ),
        ] {
            assert_eq!(now, says);
        }
    }

    #[test]
    fn theres_a_button_only_where_it_does_something() {
        let can = Yours {
            here: false,
            pressed: false,
            cannot: None,
            may_ask: true,
        };
        let now = |state, you| CardNow {
            state,
            began: true,
            players: Vec::new(),
            others: 0,
            you,
        };
        for state in [CardState::Waits, CardState::AskerLeft, CardState::Plays] {
            assert_eq!(foot(&now(state, false), &can), Foot::Play);
            let cannot = Yours {
                cannot: Some("Games run on Macs for now".to_owned()),
                ..can.clone()
            };
            let why = Foot::Says("Games run on Macs for now".to_owned());
            assert_eq!(foot(&now(state, false), &cannot), why);
            let pressed = Yours {
                pressed: true,
                ..can.clone()
            };
            assert_eq!(foot(&now(state, false), &pressed), Foot::OnItsWay);
        }
        let says = |text: &str| Foot::Says(text.to_owned());
        assert_eq!(foot(&now(CardState::Full, false), &can), says(FULL));
        for state in [CardState::Over, CardState::TooLate] {
            assert_eq!(foot(&now(state, false), &can), Foot::Again);
            let gone = Yours {
                cannot: Some("That game isn't here".to_owned()),
                ..can.clone()
            };
            assert_eq!(
                foot(&now(state, false), &gone),
                says("That game isn't here")
            );
        }
        assert_eq!(foot(&now(CardState::Unknown, false), &can), says(""));
        // Your own table, and the game there isn't open yet.
        let coming = Yours {
            pressed: true,
            ..can.clone()
        };
        assert_eq!(foot(&now(CardState::Plays, true), &coming), Foot::OnItsWay);
        // Your own board, here and elsewhere.
        assert_eq!(foot(&now(CardState::Full, true), &can), says(ELSEWHERE));
        let here = Yours { here: true, ..can };
        assert_eq!(foot(&now(CardState::Full, true), &here), Foot::Show);
        assert_eq!(foot(&now(CardState::Waits, true), &here), Foot::Show);
    }
}
