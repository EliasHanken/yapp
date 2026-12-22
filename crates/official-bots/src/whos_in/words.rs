//! What a game says: its card, the text above it, and the messages that mention people.
//!
//! The text carries the state too: it's all that search, notifications and an app without
//! cards have. Times in it are UTC and say so, since a text is the same for everyone; the
//! card shows each reader their own.

use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::{Card, Message};

use super::game::{Game, Kind, NEEDED, Person, Phase};

/// Routes of the card's buttons.
pub const IN: &str = "in";
pub const MAYBE: &str = "maybe";
pub const CANT: &str = "cant";
pub const CANCEL: &str = "cancel";

/// The longest name of a game, in characters.
pub const WHAT_CHARS: usize = 80;

pub const OVER: &str = "This one is over. Ask again with /whosin.";
pub const FULL: &str =
    "It's full: 50 people are in. Press Maybe, and In again if someone drops out.";
pub const FULL_OF_MAYBES: &str = "49 people said maybe already, and there's no room for more.";
pub const NOT_YOURS: &str =
    "Only the person who asked can cancel it. Press Can't if you're not coming.";
pub const TOO_OFTEN: &str = "That's a lot of changes at once. Wait a moment, then press again.";
pub const ASKED_A_LOT: &str = "You've asked a lot just now. Try again in a few minutes.";
pub const STARTING: &str = "I'm just starting up. Try again in a moment.";
pub const TOO_FAR: &str = "That's more than 14 days ahead. Pick a day closer by.";
pub const NO_LINKS: &str = "Leave links out of the name: just say what it is.";
pub const NAMELESS: &str = "Say what for, like /whosin Valorant 21:00 5";
const MEET: &str = "Meet in any voice channel.";

/// `typed` as a game's name, or why it can't be one. It ends up in the bot's own messages,
/// so nothing in it may mention, link or format: the name of a game never pings.
pub fn name(typed: &str) -> Result<String, String> {
    let lower = typed.to_lowercase();
    if lower.contains("://") || lower.contains("mailto:") {
        return Err(NO_LINKS.into());
    }
    let chars: Vec<char> = typed.chars().collect();
    let in_a_word = |at: usize| {
        let word = |at: Option<usize>| {
            at.and_then(|at| chars.get(at))
                .is_some_and(|c| c.is_alphanumeric())
        };
        word(at.checked_sub(1)) && word(Some(at + 1))
    };
    let plain: String = (chars.iter().enumerate())
        .map(|(at, c)| match c {
            // These look the same, and name nobody and format nothing.
            '@' => '＠',
            '*' => '＊',
            '_' if !in_a_word(at) => '＿',
            '`' => '\'',
            c => *c,
        })
        .collect();
    let name = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_end_matches(['?', ' ']);
    if name.is_empty() {
        return Err(NAMELESS.into());
    }
    if name.chars().count() > WHAT_CHARS {
        return Err(format!("Keep the name to {WHAT_CHARS} characters."));
    }
    Ok(name.to_owned())
}

/// `typed` as how many people it takes, or why not.
pub fn needed(typed: Option<f64>) -> Result<u32, String> {
    let Some(typed) = typed else {
        return Ok(super::game::NEEDED_UNSAID);
    };
    let (least, most) = (*NEEDED.start(), *NEEDED.end());
    let whole = typed.fract() == 0.0 && (f64::from(least)..=f64::from(most)).contains(&typed);
    match whole {
        true => Ok(typed as u32),
        false => Err(format!(
            "How many people do you need, you included? A whole number from {least} to {most}."
        )),
    }
}

/// The question's message at `now`: its text, card and buttons.
pub fn message(game: &Game, now: OffsetDateTime) -> Message {
    let message = Message::text(text(game, now)).card(card(game));
    match game.open(now) {
        true => message
            .primary(IN, "In")
            .button(MAYBE, "Maybe")
            .button(CANT, "Can't")
            .danger(CANCEL, "Cancel it"),
        false => message,
    }
}

fn text(game: &Game, now: OffsetDateTime) -> String {
    let (what, going) = (&game.what, game.going.len());
    let phase = game.phase(now);
    let line = match phase {
        Phase::Asking => format!("Who's in for {what}? {} in", so_far(game)),
        Phase::On => format!("It's on: {what}. {} in", so_far(game)),
        Phase::Short => format!("{what}: {} said yes", so_far(game)),
        Phase::Over if game.enough() => format!("{what} is over. {going} were in"),
        Phase::Over => format!("{what} is over. {} said yes", so_far(game)),
        Phase::Cancelled => format!("{what} is cancelled"),
    };
    match game.at {
        Some(at) => format!("{line} · {}", in_utc(at)),
        None => line,
    }
}

/// "3 of 5", or "7" once that's more than it takes.
fn so_far(game: &Game) -> String {
    let going = game.going.len();
    match going > game.needed as usize {
        true => going.to_string(),
        false => format!("{going} of {}", game.needed),
    }
}

fn card(game: &Game) -> Card {
    let going = u32::try_from(game.going.len()).unwrap_or(u32::MAX);
    let ids = |people: &[Person]| people.iter().map(|p| p.id).collect::<Vec<_>>();
    let card = match game.at {
        Some(at) => Card::new().time("Starts", at),
        None => Card::new().time("Asked", game.asked_at),
    };
    let progress = match going > game.needed {
        true => format!("{going} in. Needed"),
        false => "So far".to_owned(),
    };
    card.people("Asked by", [game.asker])
        .progress(progress, going.min(game.needed), game.needed)
        .people("In", ids(&game.going))
        .people("Maybe", ids(&game.maybe))
}

/// A message of `kind` about `game`, mentioning those who are in.
pub fn telling(game: &Game, kind: Kind, now: OffsetDateTime) -> Message {
    let what = &game.what;
    let starts = game.at.map(|at| until(at, now));
    let line = match (kind, starts) {
        (Kind::On, Some(starts)) if game.starts_soon(now) => {
            format!("It's on: {what}, {starts}. {MEET}")
        }
        (Kind::On, Some(starts)) => format!("It's on: {what}, {starts}."),
        (Kind::On, None) => format!("It's on: {what}, now. {MEET}"),
        (Kind::Soon, starts) => {
            let starts = starts.unwrap_or_else(|| "now".into());
            let short = match game.enough() {
                true => String::new(),
                false => format!(" {} are in.", so_far(game)),
            };
            format!("{what} starts {starts}.{short} {MEET}")
        }
        (Kind::Cancelled, _) => format!("{what} is cancelled."),
    };
    // Who cancelled it knows.
    let mentions: Vec<String> = (game.going.iter())
        .filter(|p| kind != Kind::Cancelled || p.id != game.asker)
        .map(|p| format!("@{}", p.username))
        .collect();
    Message::text(format!("{line}\n{}", mentions.join(" ")).trim_end())
}

/// "in 10 minutes", "in 1 hour 30 minutes", "in 2 days 12 hours", or "now".
fn until(at: OffsetDateTime, now: OffsetDateTime) -> String {
    let left = Duration::try_from(at - now).unwrap_or_default();
    // The nearest minute, as the app counts on the card.
    let minutes = (left.as_secs() + 30) / 60;
    // To the minute, to five minutes, or to the hour: what matters that far ahead.
    let step = match minutes {
        0 => return "now".into(),
        1..60 => 1,
        60..720 => 5,
        _ => 60,
    };
    let minutes = (minutes + step / 2) / step * step;
    let parts = match minutes {
        ..2880 => [(minutes / 60, "hour"), (minutes % 60, "minute")],
        _ => [(minutes / 1440, "day"), (minutes % 1440 / 60, "hour")],
    };
    let said = parts.iter().filter(|(n, _)| *n > 0).map(|(n, unit)| {
        let plural = if *n == 1 { "" } else { "s" };
        format!(" {n} {unit}{plural}")
    });
    format!("in{}", said.collect::<String>())
}

/// "Tue 22 Dec, 20:00 UTC".
fn in_utc(at: OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    let short = |word: String| word.chars().take(3).collect::<String>();
    format!(
        "{} {} {}, {:02}:{:02} UTC",
        short(at.weekday().to_string()),
        at.day(),
        short(at.month().to_string()),
        at.hour(),
        at.minute()
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use time::macros::datetime;
    use yapp_bot::types::{ComponentDto, UserId, WidgetNode};

    use super::super::game::Answer;
    use super::*;

    const ASKED: OffsetDateTime = datetime!(2026-12-22 18:00 UTC);
    const EIGHT: OffsetDateTime = datetime!(2026-12-22 20:00 UTC);

    fn person(name: &str) -> Person {
        Person {
            id: UserId::new(),
            username: name.into(),
        }
    }

    fn game(needed: u32, others: &[&str]) -> Game {
        let mut g = Game::new("Valorant".into(), Some(EIGHT), needed, person("ada"), ASKED);
        for name in others {
            g.answer(person(name), Answer::In, ASKED).unwrap();
        }
        g
    }

    fn buttons(m: &Message) -> Vec<&str> {
        let components = m.components.iter();
        components
            .filter_map(|c| match c {
                ComponentDto::Button(b) => Some(b.label.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_name_never_mentions_links_or_formats() {
        assert_eq!(name("  Rocket   League? ").unwrap(), "Rocket League");
        let shouty = name("@ada @everyone `x`").unwrap();
        assert!(!shouty.contains('@') && !shouty.contains('`'), "{shouty}");
        // Bold and italic would dress a name up as the bot's own words.
        let dressed = name("**YAPP** *says* _so_ __x__ a_b").unwrap();
        assert_eq!(dressed, "＊＊YAPP＊＊ ＊says＊ ＿so＿ ＿＿x＿＿ a_b");
        assert_eq!(name("[free](HTTPS://x.example)"), Err(NO_LINKS.into()));
        assert_eq!(name("mailto:x@example.org"), Err(NO_LINKS.into()));
        assert_eq!(name(" ? "), Err(NAMELESS.into()));
        assert!(name(&"é".repeat(WHAT_CHARS)).is_ok());
        assert!(name(&"é".repeat(WHAT_CHARS + 1)).is_err());
    }

    #[test]
    fn how_many_is_a_whole_number_people_can_mean() {
        assert_eq!(needed(None), Ok(2));
        assert_eq!(needed(Some(5.0)), Ok(5));
        for wrong in [0.0, 1.0, 2.5, 51.0, -3.0, f64::NAN, f64::INFINITY] {
            assert!(needed(Some(wrong)).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_text_says_where_it_is_without_the_card() {
        let said = |g: &Game, now| message(g, now).body;
        let g = game(5, &["bo", "cy"]);
        assert_eq!(
            said(&g, ASKED),
            "Who's in for Valorant? 3 of 5 in · Tue 22 Dec, 20:00 UTC"
        );
        assert_eq!(
            said(&g, EIGHT),
            "Valorant: 3 of 5 said yes · Tue 22 Dec, 20:00 UTC"
        );
        let over = EIGHT + super::super::game::CLOSES_AFTER;
        assert!(said(&g, over).starts_with("Valorant is over. 3 of 5 said yes"));
        let g = game(2, &["bo"]);
        assert!(said(&g, ASKED).starts_with("It's on: Valorant. 2 of 2 in"));
        let mut g = game(2, &["bo", "cy"]);
        assert!(said(&g, ASKED).starts_with("It's on: Valorant. 3 in"));
        assert!(said(&g, over).starts_with("Valorant is over. 3 were in"));
        assert_eq!(buttons(&message(&g, over)), Vec::<&str>::new());
        assert_eq!(
            buttons(&message(&g, ASKED)),
            ["In", "Maybe", "Can't", "Cancel it"]
        );
        g.cancel(g.asker, ASKED).unwrap();
        assert!(said(&g, ASKED).starts_with("Valorant is cancelled"));
        assert!(buttons(&message(&g, ASKED)).is_empty());
    }

    #[test]
    fn the_card_names_people_by_id_and_never_counts_past_whats_needed() {
        let g = game(2, &["bo", "cy"]);
        let nodes = card(&g).into_nodes();
        let WidgetNode::Progress { value, max, label } = &nodes[2] else {
            panic!("{nodes:?}")
        };
        assert_eq!((*value, *max), (2, 2));
        assert_eq!(label.as_deref(), Some("3 in. Needed"));
        let WidgetNode::People { ids, .. } = &nodes[3] else {
            panic!("{nodes:?}")
        };
        assert_eq!(ids.len(), 3);
        assert_eq!(nodes.len(), 4, "nobody said maybe: no such group");
    }

    #[test]
    fn a_message_mentions_those_who_are_in_and_nobody_else() {
        let mut g = game(2, &["bo"]);
        g.answer(person("di"), Answer::Maybe, ASKED).unwrap();
        assert_eq!(
            telling(&g, Kind::On, ASKED).body,
            "It's on: Valorant, in 2 hours.\n@ada @bo"
        );
        let soon = EIGHT - Duration::from_secs(600);
        assert_eq!(
            telling(&g, Kind::Soon, soon).body,
            "Valorant starts in 10 minutes. Meet in any voice channel.\n@ada @bo"
        );
        let bo = g.going[1].clone();
        g.answer(bo, Answer::Cant, soon).unwrap();
        assert_eq!(
            telling(&g, Kind::Soon, soon).body,
            "Valorant starts in 10 minutes. 1 of 2 are in. Meet in any voice channel.\n@ada"
        );
        // Its asker cancelled it: nobody else is in, so nobody is mentioned.
        assert_eq!(
            telling(&g, Kind::Cancelled, soon).body,
            "Valorant is cancelled."
        );
        assert!(
            telling(&game(2, &["bo"]), Kind::On, EIGHT)
                .body
                .contains(", now.")
        );
    }

    #[test]
    fn how_long_until_it_starts_is_never_far_off() {
        for (minutes, said) in [
            (0, "now"),
            (1, "in 1 minute"),
            (59, "in 59 minutes"),
            (60, "in 1 hour"),
            (62, "in 1 hour"),
            (90, "in 1 hour 30 minutes"),
            (119, "in 2 hours"),
            (179, "in 3 hours"),
            (12 * 60 + 40, "in 13 hours"),
            (36 * 60, "in 36 hours"),
            (48 * 60, "in 2 days"),
            (60 * 60, "in 2 days 12 hours"),
            (72 * 60 - 1, "in 3 days"),
            (14 * 24 * 60, "in 14 days"),
        ] {
            let at = ASKED + Duration::from_secs(minutes * 60);
            assert_eq!(until(at, ASKED), said, "{minutes}");
        }
    }

    /// To the nearest minute, as the app counts on the card above the message
    /// (`cards.rs` in client-core has the same moments).
    #[test]
    fn a_part_of_a_minute_rounds_as_on_the_card() {
        for (seconds, said) in [
            (29, "now"),
            (30, "in 1 minute"),
            (50 * 60 + 29, "in 50 minutes"),
            (50 * 60 + 30, "in 51 minutes"),
            (59 * 60 + 30, "in 1 hour"),
        ] {
            let at = ASKED + Duration::from_secs(seconds);
            assert_eq!(until(at, ASKED), said, "{seconds}");
        }
    }

    #[test]
    fn fifty_mentions_fit_one_message() {
        let long = "x".repeat(32);
        let g = game(2, &vec![long.as_str(); 49]);
        let said = telling(&g, Kind::Soon, ASKED).body;
        assert!(said.chars().count() < 4000);
        assert_eq!(yapp_domain::mentioned_names(&said).len(), 2, "each once");
    }
}
