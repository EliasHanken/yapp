//! The little a bot says in the chat: that something went wrong and why, and that it's well
//! again. Everything else is on its panel.
//!
//! Words that come from the machine go in the card, where a name in them calls nobody.

use time::Duration;
use yapp_bot::types::UserId;
use yapp_bot::{Card, Message};

use crate::parts;
use crate::state::{Condition, Id};
use crate::watch::Trouble;

/// The route of the button with which somebody says that they're on it: `on-it:minecraft`.
pub const ON_IT: &str = "on-it";

/// So much of what happened is told in the chat. The panel has all of it.
const STEPS: usize = 8;

/// Something went wrong with `program`, which its machine calls `id`: called to `admins`, by
/// username. Said once, and then changed in its place: who's on it, and without a button once
/// it's over.
pub fn wrong(id: &Id, program: &str, trouble: &Trouble<UserId>, admins: &[String]) -> Message {
    let mut says = match trouble.state {
        Condition::Stopped => format!("**{program}** is down."),
        Condition::Restarting => format!("**{program}** starts over and over."),
        _ => format!("**{program}** isn't well."),
    };
    for admin in admins {
        says.push_str(&format!(" @{admin}"));
    }
    let mut card = Card::new();
    if let Some(since) = trouble.since() {
        let label = match trouble.state {
            Condition::Stopped => "Down since",
            _ => "Since",
        };
        card = card.time(label, since);
    }
    if let Some(playing) = were_playing(&trouble.playing) {
        card = card.text(playing);
    }
    card = card.list(&trouble.tried).text(&trouble.why);
    if let Some(line) = &trouble.line {
        card = card.text(line);
    }
    let card = card.people("On it", trouble.on_it);
    let message = Message::text(says).card(card);
    match trouble.on_it.is_some() || trouble.over {
        true => message,
        false => message.button(format!("{ON_IT}:{id}"), "I'm on it"),
    }
}

/// It's well again.
pub fn well(program: &str, trouble: &Trouble<UserId>) -> Message {
    let says = match trouble.lasted() {
        Some(lasted) => format!("**{program}** is back after {}.", in_words(lasted)),
        None => format!("**{program}** is back."),
    };
    // What happened when, the end of it if it's long. Each reads the times in their own zone.
    let steps = &trouble.steps[trouble.steps.len().saturating_sub(STEPS)..];
    let card = steps.iter().fold(Card::new(), |card, step| {
        card.time(parts::step(&step.what), step.at)
    });
    let card = card.people("Thanks to", trouble.helper().copied());
    match card.is_empty() {
        true => Message::text(says),
        false => Message::text(says).card(card),
    }
}

fn were_playing(names: &[String]) -> Option<String> {
    Some(match names {
        [] => return None,
        [one] => format!("{one} was playing."),
        names => format!("{} people were playing: {}.", names.len(), listed(names)),
    })
}

/// "Mira, Robin and Bo", and of many only the first few.
pub fn listed(names: &[String]) -> String {
    const MOST: usize = 5;
    match names {
        [] => String::new(),
        [one] => one.clone(),
        names if names.len() > MOST => {
            let more = names.len() - MOST;
            format!("{} and {more} more", names[..MOST].join(", "))
        }
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// "4 minutes".
fn in_words(time: Duration) -> String {
    let (number, unit) = match time.whole_seconds() {
        ..60 => return "less than a minute".to_owned(),
        seconds @ 60..3_600 => (seconds / 60, "minute"),
        seconds @ 3_600..86_400 => (seconds / 3_600, "hour"),
        seconds => (seconds / 86_400, "day"),
    };
    match number {
        1 => format!("a{} {unit}", if unit == "hour" { "n" } else { "" }),
        many => format!("{many} {unit}s"),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use time::macros::datetime;
    use yapp_bot::types::{ComponentDto, WidgetNode};

    use super::*;
    use crate::state::What;
    use crate::watch::{Happened, Step};

    fn card(message: &Message) -> &[WidgetNode] {
        let card = message.components.iter().find_map(|part| match part {
            ComponentDto::Card(card) => Some(&card.content[..]),
            _ => None,
        });
        card.unwrap_or_default()
    }

    fn buttons(message: &Message) -> Vec<&str> {
        let buttons = message.components.iter().filter_map(|part| match part {
            ComponentDto::Button(button) => Some(button.custom_id.as_str()),
            _ => None,
        });
        buttons.collect()
    }

    #[test]
    fn it_says_little_and_a_players_name_calls_nobody() {
        let ada = UserId::new();
        let at = datetime!(2026-12-25 20:41 UTC);
        let mut trouble = Trouble {
            state: Condition::Stopped,
            why: "It used up its memory.".to_owned(),
            line: Some("Out of memory".to_owned()),
            helps: Some(What::Memory),
            playing: vec!["@everyone".to_owned(), "Bo".to_owned()],
            tried: vec!["The machine answers".to_owned()],
            on_it: None,
            said: Vec::new(),
            steps: vec![Step {
                at,
                what: Happened::Wrong("It used up its memory.".to_owned()),
            }],
            over: false,
        };
        let id: Id = "minecraft".parse().unwrap();
        let says = |trouble: &_| wrong(&id, "Minecraft", trouble, &["ada".to_owned()]);
        let down = says(&trouble);
        assert_eq!(down.body, "**Minecraft** is down. @ada");
        let text = |text: &str| WidgetNode::Text { text: text.into() };
        assert_eq!(
            card(&down),
            [
                WidgetNode::Time {
                    label: Some("Down since".to_owned()),
                    at
                },
                text("2 people were playing: @everyone and Bo."),
                WidgetNode::List {
                    items: vec![text("The machine answers")]
                },
                text("It used up its memory."),
                text("Out of memory"),
            ]
        );
        assert_eq!(buttons(&down), ["on-it:minecraft"]);

        // Mira is on it, so nobody else has to be.
        let mira = UserId::new();
        trouble.on_it = Some(mira);
        let taken = says(&trouble);
        assert_eq!(taken.body, down.body);
        let last = card(&taken).last();
        assert!(matches!(last, Some(WidgetNode::People { ids, .. }) if *ids == [mira]));
        assert_eq!(buttons(&taken), [""; 0]);
        trouble.on_it = None;

        let did = Happened::Did(ada, What::Memory, Some("6".to_owned()));
        for (minutes, what) in [(3, did), (4, Happened::Well)] {
            let at = at + Duration::minutes(minutes);
            trouble.steps.push(Step { at, what });
        }
        trouble.over = true;
        assert_eq!(buttons(&says(&trouble)), [""; 0]);
        let back = well("Minecraft", &trouble);
        assert_eq!(back.body, "**Minecraft** is back after 4 minutes.");
        let [story @ .., WidgetNode::People { ids, .. }] = card(&back) else {
            panic!("{back:?}");
        };
        assert_eq!(*ids, [ada]);
        let steps = trouble.steps.iter();
        let steps = steps.map(|step| WidgetNode::Time {
            label: Some(parts::step(&step.what)),
            at: step.at,
        });
        assert_eq!(story, steps.collect::<Vec<_>>());
        assert_eq!(story.len(), 3);
    }

    #[test]
    fn times_and_names_read_as_people_say_them() {
        let words = |seconds| in_words(Duration::seconds(seconds));
        assert_eq!(words(12), "less than a minute");
        assert_eq!(words(61), "a minute");
        assert_eq!(words(3_700), "an hour");
        assert_eq!(words(200_000), "2 days");
        let names = ["A", "B", "C", "D", "E", "F", "G"].map(str::to_owned);
        assert_eq!(listed(&names), "A, B, C, D, E and 2 more");
        assert_eq!(listed(&names[..3]), "A, B and C");
    }
}
