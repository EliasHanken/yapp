//! What's said of talking aside, as plain sentences: the same words on screen and for a
//! screen reader.

use yapp_client_core::call::{AsideWay, TalkingAside};
use yapp_domain::UserId;
use yapp_protocol::aside::AsideDto;

use super::AsideAction;
use crate::voice::Tone;

/// "Bo", "Bo and Eve", "Bo, Eve and Cem".
pub(crate) fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// `said` inside a sentence: names keep their capitals.
pub(crate) fn within(said: String) -> String {
    let mut chars = said.chars();
    let first = chars.next().map(char::to_lowercase);
    first.into_iter().flatten().chain(chars).collect()
}

/// What a person's menu calls `action` for someone called `name`.
pub(crate) fn action_label(action: AsideAction, name: &str) -> String {
    match action {
        AsideAction::TalkTo => format!("Talk aside to {name}"),
        AsideAction::Add | AsideAction::Full => format!("Talk aside to {name} too"),
        AsideAction::Remove => format!("Stop talking aside to {name}"),
    }
}

/// What's said of someone who talks aside right now, by what `aside` on their seat says:
/// to you (`me`) and whoever else, or to others, by name. Nothing while they only have
/// people chosen: then the room hears them as always.
pub(crate) fn mark(
    aside: &AsideDto,
    me: UserId,
    name_of: impl Fn(UserId) -> String,
) -> Option<String> {
    if !aside.talking {
        return None;
    }
    let others: Vec<String> = (aside.to.people())
        .filter(|one| *one != me)
        .map(name_of)
        .collect();
    Some(match (aside.to.has(me), others.is_empty()) {
        (true, true) => "Aside to you".to_owned(),
        (true, false) => format!("Aside to you and {}", listed(&others)),
        (false, _) => format!("Talking aside to {}", listed(&others)),
    })
}

/// The same where there's room for a name and no more, beside the mark of talking aside.
pub(crate) fn whom_to(
    aside: &AsideDto,
    me: UserId,
    name_of: impl Fn(UserId) -> String,
) -> Option<String> {
    if !aside.talking {
        return None;
    }
    let first = match aside.to.has(me) {
        true => "you".to_owned(),
        false => name_of(aside.to.people().next()?),
    };
    Some(match aside.to.people().count() {
        1 => first,
        n => format!("{first} +{}", n - 1),
    })
}

/// The same as a sentence about them, for the line in your bar.
pub(crate) fn talks_to_you(name: &str, others: &[String]) -> String {
    match others.is_empty() {
        true => format!("{name} talks aside to you"),
        false => format!("{name} talks aside to you and {}", listed(others)),
    }
}

/// "You can't hear Ada": why can't be told.
pub(crate) fn unheard(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| format!("You can't hear {}", listed(names)))
}

/// Your chip: whom it's for, and how it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Chip {
    pub(crate) heading: String,
    pub(crate) line: String,
    pub(crate) tone: Tone,
}

/// How you hold it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Holding<'a> {
    /// The key set for it, as it's shown.
    pub(crate) key: Option<&'a str>,
    /// Held without the key down, until it's pressed again.
    pub(crate) locked: bool,
    /// You're deafened: it can't be used.
    pub(crate) deafened: bool,
    /// Everyone in the call hears you while you don't hold it: you aren't muted, and with
    /// push-to-talk its key is down.
    pub(crate) room_hears: bool,
}

/// What your chip says, short enough that with a name or two it's one line in your bar: with those you chose called `names`; `hearing` are those of them who
/// aren't deafened.
pub(crate) fn chip(
    aside: &TalkingAside,
    names: &[String],
    hearing: &[String],
    holding: Holding<'_>,
) -> Chip {
    let heading = match names.is_empty() {
        true => "Aside: nobody".to_owned(),
        false => format!("Aside: {}", names.join(", ")),
    };
    let nobody = "nobody hears you";
    let everyone = "everyone hears you";
    let (line, tone) = match (aside.held, aside.way) {
        (false, _) if holding.deafened => ("Undeafen to talk aside".to_owned(), Tone::Quiet),
        // Why was said as it was refused (`Shell::aside_changed`).
        (true, _) if aside.refused.is_some() => (format!("Not ready: {nobody}"), Tone::Warn),
        (true, _) if names.is_empty() => (format!("Nobody there: {nobody}"), Tone::Warn),
        (true, AsideWay::Open) if hearing.is_empty() => (format!("Deafened: {nobody}"), Tone::Warn),
        (true, AsideWay::Open) if holding.locked => {
            (format!("Still only {}", hear_you(hearing)), Tone::Good)
        }
        (true, AsideWay::Open) => (format!("Only {}", hear_you(hearing)), Tone::Good),
        (true, AsideWay::Failed) => (format!("Not ready: {nobody}"), Tone::Warn),
        (true, _) => (format!("Getting ready: {nobody}"), Tone::Warn),
        // You only chose them so far: whoever takes that for the whole of it tells the room.
        (false, AsideWay::Failed) if holding.room_hears => {
            (format!("Trying again: {everyone}"), Tone::Warn)
        }
        (false, AsideWay::Failed) => ("Trying again…".to_owned(), Tone::Warn),
        (false, AsideWay::Ready | AsideWay::Open) if holding.room_hears => {
            let hold = holding.key.unwrap_or("this");
            let line = format!("Everyone hears you until you hold {hold}");
            (line, Tone::Quiet)
        }
        (false, AsideWay::Ready | AsideWay::Open) => match holding.key {
            Some(key) => (format!("Hold {key} to talk to them"), Tone::Quiet),
            None => ("Hold this to talk to them".to_owned(), Tone::Quiet),
        },
        (false, AsideWay::GettingReady | AsideWay::Off) if holding.room_hears => {
            (format!("Getting ready: {everyone}"), Tone::Quiet)
        }
        (false, AsideWay::GettingReady | AsideWay::Off) => {
            ("Getting ready…".to_owned(), Tone::Quiet)
        }
    };
    Chip {
        heading,
        line,
        tone,
    }
}

/// All that your chip says from the choice of `names` until you let go again, and whether
/// you hold it then. While you don't, both with the room hearing you and without: you may
/// mute yourself, or let go of push-to-talk, meanwhile.
pub(crate) fn through_a_hold(
    names: &[String],
    hearing: &[String],
    holding: Holding<'_>,
) -> [(String, bool); 10] {
    let says = |held, way, locked, room_hears| {
        let aside = TalkingAside {
            to: Vec::new(),
            held,
            way,
            refused: None,
        };
        let holding = Holding {
            locked,
            room_hears,
            ..holding
        };
        let line = chip(&aside, names, hearing, holding).line;
        (line, held)
    };
    [
        says(false, AsideWay::GettingReady, false, false),
        says(false, AsideWay::GettingReady, false, true),
        says(false, AsideWay::Ready, false, false),
        says(false, AsideWay::Ready, false, true),
        says(true, AsideWay::GettingReady, false, false),
        says(true, AsideWay::Open, false, false),
        says(true, AsideWay::Open, true, false),
        says(true, AsideWay::Failed, false, false),
        says(false, AsideWay::Failed, false, false),
        says(false, AsideWay::Failed, false, true),
    ]
}

/// "Bo hears you", "Bo and Eve hear you".
fn hear_you(names: &[String]) -> String {
    match names.len() {
        1 => format!("{} hears you", listed(names)),
        _ => format!("{} hear you", listed(names)),
    }
}

/// Those you chose who are deafened: they wouldn't hear you.
pub(crate) fn deafened(names: &[String]) -> Option<String> {
    match names {
        [] => None,
        [one] => Some(format!("{one} is deafened and won't hear you")),
        many => Some(format!("{} are deafened and won't hear you", listed(many))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(of: &[&str]) -> Vec<String> {
        of.iter().map(|name| (*name).to_owned()).collect()
    }

    fn aside(held: bool, way: AsideWay) -> TalkingAside {
        TalkingAside {
            to: Vec::new(),
            held,
            way,
            refused: None,
        }
    }

    #[test]
    fn names_are_listed_as_one_would_say_them() {
        assert_eq!(listed(&names(&[])), "");
        assert_eq!(listed(&names(&["Bo"])), "Bo");
        assert_eq!(listed(&names(&["Bo", "Eve"])), "Bo and Eve");
        assert_eq!(listed(&names(&["Bo", "Eve", "Cem"])), "Bo, Eve and Cem");
    }

    #[test]
    fn everyone_is_told_who_talks_aside_to_whom_and_only_while_they_do() {
        let [me, bo, eve] = [UserId::new(), UserId::new(), UserId::new()];
        let name_of = |user| match user {
            user if user == bo => "Bo".to_owned(),
            user if user == eve => "Eve".to_owned(),
            _ => "You".to_owned(),
        };
        let seat = |to: &[UserId], talking| AsideDto {
            to: to.iter().copied().collect(),
            talking,
        };
        let said = |to: &[UserId], talking| mark(&seat(to, talking), me, name_of);
        assert_eq!(said(&[me], true).as_deref(), Some("Aside to you"));
        let both = said(&[me, eve], true);
        assert_eq!(both.as_deref(), Some("Aside to you and Eve"));
        let others = said(&[bo, eve], true).expect("said");
        assert!(others.starts_with("Talking aside to "), "{others}");
        assert!(others.contains("Bo") && others.contains("Eve"), "{others}");
        assert_eq!(
            said(&[me, bo], false),
            None,
            "only chosen: the room hears them"
        );
        // On a tile, where a sentence would be cut off before it says whom.
        let short = |to: &[UserId], talking| whom_to(&seat(to, talking), me, name_of);
        assert_eq!(short(&[me], true).as_deref(), Some("you"));
        assert_eq!(short(&[bo], true).as_deref(), Some("Bo"));
        assert_eq!(short(&[me, bo, eve], true).as_deref(), Some("you +2"));
        assert_eq!(short(&[bo, eve], false), None);
    }

    #[test]
    fn the_chip_says_who_hears_you_and_never_more_than_is_true() {
        let them = names(&["Bo", "Eve"]);
        let key = Holding {
            key: Some("F8"),
            ..Holding::default()
        };
        let says = |held, way| chip(&aside(held, way), &them, &them, key).line;
        assert_eq!(says(false, AsideWay::GettingReady), "Getting ready…");
        assert_eq!(says(false, AsideWay::Ready), "Hold F8 to talk to them");
        assert_eq!(says(true, AsideWay::Open), "Only Bo and Eve hear you");
        for way in [AsideWay::GettingReady, AsideWay::Ready, AsideWay::Off] {
            let line = says(true, way);
            assert!(line.contains("nobody hears you"), "{way:?}: {line}");
        }
        assert!(says(true, AsideWay::Failed).contains("nobody hears you"));
        assert_eq!(
            chip(&aside(false, AsideWay::Ready), &them, &them, key).heading,
            "Aside: Bo, Eve"
        );
    }

    #[test]
    fn held_with_nobody_left_or_a_refusal_it_says_that_nobody_hears_you() {
        let nobody = chip(&aside(true, AsideWay::Open), &[], &[], Holding::default());
        assert_eq!(nobody.heading, "Aside: nobody");
        assert!(nobody.line.contains("nobody hears you"), "{}", nobody.line);
        assert_eq!(nobody.tone, Tone::Warn);
        let refused = TalkingAside {
            refused: Some("The server can't be reached.".into()),
            ..aside(true, AsideWay::Ready)
        };
        let bo = names(&["Bo"]);
        let refused = chip(&refused, &bo, &bo, Holding::default());
        assert!(refused.line.contains("nobody hears you"), "{refused:?}");
        assert_eq!(refused.tone, Tone::Warn);
    }

    #[test]
    fn without_a_key_the_chip_is_what_you_hold_and_locked_it_says_still() {
        let them = names(&["Bo"]);
        let ready = aside(false, AsideWay::Ready);
        let none = chip(&ready, &them, &them, Holding::default());
        assert_eq!(none.line, "Hold this to talk to them");
        let locked = Holding {
            locked: true,
            ..Holding::default()
        };
        let open = chip(&aside(true, AsideWay::Open), &them, &them, locked);
        assert_eq!(open.line, "Still only Bo hears you");
        let deaf = Holding {
            deafened: true,
            ..Holding::default()
        };
        assert_eq!(
            chip(&ready, &them, &them, deaf).line,
            "Undeafen to talk aside"
        );
    }

    #[test]
    fn until_you_hold_it_the_chip_says_that_everyone_hears_you_if_they_do() {
        let them = names(&["Bo"]);
        let says = |way, key, room_hears| {
            let holding = Holding {
                key,
                room_hears,
                ..Holding::default()
            };
            chip(&aside(false, way), &them, &them, holding).line
        };
        let until = "Everyone hears you until you hold";
        assert_eq!(says(AsideWay::Ready, None, true), format!("{until} this"));
        assert_eq!(
            says(AsideWay::Ready, Some("F8"), true),
            format!("{until} F8")
        );
        for way in [AsideWay::GettingReady, AsideWay::Failed] {
            let line = says(way, None, true);
            assert!(line.contains("everyone hears you"), "{way:?}: {line}");
        }
        for way in [AsideWay::GettingReady, AsideWay::Ready, AsideWay::Failed] {
            let line = says(way, None, false).to_lowercase();
            assert!(!line.contains("everyone"), "muted, {way:?}: {line}");
        }
    }

    #[test]
    fn whoever_is_deafened_isnt_said_to_hear_you() {
        let them = names(&["Bo", "Eve"]);
        let open = aside(true, AsideWay::Open);
        for locked in [false, true] {
            let holding = Holding {
                locked,
                ..Holding::default()
            };
            let one = chip(&open, &them, &them[1..], holding);
            assert!(one.line.ends_with("nly Eve hears you"), "{}", one.line);
            assert_eq!(one.tone, Tone::Good);
            let none = chip(&open, &them, &[], holding);
            assert!(none.line.contains("nobody hears you"), "{}", none.line);
            assert_eq!(none.tone, Tone::Warn);
            assert_eq!(none.heading, "Aside: Bo, Eve", "still chosen");
        }
    }

    #[test]
    fn the_menu_says_whom_in_words() {
        assert_eq!(action_label(AsideAction::TalkTo, "Bo"), "Talk aside to Bo");
        assert_eq!(action_label(AsideAction::Add, "Bo"), "Talk aside to Bo too");
        let stop = action_label(AsideAction::Remove, "Bo");
        assert_eq!(stop, "Stop talking aside to Bo");
    }

    #[test]
    fn someone_you_cant_hear_is_named() {
        assert_eq!(unheard(&[]), None);
        let one = unheard(&names(&["Ada"]));
        assert_eq!(one.as_deref(), Some("You can't hear Ada"));
        let deaf = deafened(&names(&["Bo"]));
        assert_eq!(deaf.as_deref(), Some("Bo is deafened and won't hear you"));
    }
}
