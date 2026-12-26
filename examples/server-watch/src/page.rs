//! What the message says: a line anyone can read at a glance, and a card with the rest.
//!
//! Moments are always in the card, where each reader sees them on their own clock. The
//! text can't do that, so it never says a time.

use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::{Card, Message};

use crate::config::Thing;
use crate::watch::{Health, Since, Watch};

/// The button's name for its handler (`on-it:<id>`).
pub const ON_IT: &str = "on-it";

/// "Last looked" is made new at least this often, also when nothing happens. A message
/// can't tell that its bot has died, so it tells people what to look for.
pub const HEARTBEAT: Duration = Duration::from_secs(15 * 60);
const IF_I_AM_GONE: &str = "Last looked over 20 minutes ago? Then I'm not running.";

/// What a card's lines may hold, and as many numbers as fit on a page people read.
const MAX_TITLE: usize = 80;
const MAX_VALUE: usize = 200;
const MAX_WHY: usize = 500;
const MAX_ROWS: usize = 10;

/// The message for `thing`. `whole` leaves nothing out; without it, the source's own words
/// are, for when the server wouldn't take them.
pub fn message(thing: &Thing, watch: &Watch, whole: bool) -> Message {
    let bad = watch.health.is_bad();
    let mut body = headline(&thing.name, watch.health);
    // Naming someone in an edit reaches their Activity, once; it's taken back when the
    // name goes, so when someone is on it or it's over.
    if bad && watch.on_it.is_empty() {
        for name in &thing.tell {
            body.push_str(&format!(" @{name}"));
        }
    }
    let mut message = Message::text(body)
        .card(card(watch, whole))
        .note(IF_I_AM_GONE);
    if bad {
        message = message.primary(format!("{ON_IT}:{}", thing.id), "I'm on it");
    }
    message
}

fn headline(name: &str, health: Health) -> String {
    match health {
        Health::New => format!("I'm taking a first look at **{name}**."),
        Health::Up => format!("**{name}** is up."),
        Health::Trouble => format!("**{name}** is up, but something's wrong."),
        Health::Down => format!("**{name}** is down."),
        Health::Silent => format!("I can't reach **{name}**, so I don't know how it is."),
    }
}

fn card(watch: &Watch, whole: bool) -> Card {
    let mut card = Card::new();
    if let Some(why) = watch.why.as_ref().filter(|_| whole)
        && let Some(why) = plain(why, MAX_WHY)
    {
        card = card.text(why);
    }
    if let Some(since) = watch.since {
        card = card.time(since_label(watch.health, since), moment(since));
    }
    for row in watch.rows.iter().filter(|_| whole).take(MAX_ROWS) {
        let (title, value) = (plain(&row.title, MAX_TITLE), plain(&row.value, MAX_VALUE));
        if let (Some(title), Some(value)) = (title, value) {
            card = card.row(title, value);
        }
    }
    card = card.people("On it", watch.on_it.iter().copied());
    if let (Health::Up, Some(last)) = (watch.health, &watch.last) {
        let what = match last.worst {
            Health::Trouble => "Something was wrong",
            Health::Silent => "I couldn't reach it",
            _ => "It was down",
        };
        card = card
            .text(format!("{what} for {}.", last.length()))
            .time("It's been well again since", moment(last.until));
    }
    match watch.looked {
        Some(looked) => card.time("Last looked", looked),
        None => card,
    }
}

fn since_label(health: Health, since: Since) -> &'static str {
    match (health, since) {
        (Health::Silent, Since::Before(_)) => "Never heard from it, first tried",
        (Health::Silent, _) => "Haven't heard from it since",
        (_, Since::At(_)) => "Since",
        (_, Since::After(_)) => "Some time after",
        (_, Since::Before(_)) => "Already so at my first look",
    }
}

fn moment(since: Since) -> OffsetDateTime {
    match since {
        Since::At(at) | Since::After(at) | Since::Before(at) => at,
    }
}

/// Words that come from elsewhere (a player's name can be in them), as one line that names
/// nobody and formats nothing, or nothing if nothing's left. The server refuses a whole
/// message for one invisible character, so those go too.
fn plain(text: &str, max: usize) -> Option<String> {
    let seen = |c: &char| {
        !matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
    };
    let harmless = |c| match c {
        '@' => '＠',
        '*' => '＊',
        '_' => '＿',
        '`' => '\'',
        c if c.is_control() => ' ',
        c => c,
    };
    let text: String = text.chars().filter(seen).map(harmless).collect();
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(max).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::source::{Answer, Row, State};
    use time::macros::datetime;
    use yapp_bot::types::{ComponentDto, UserId, WidgetNode};

    const NOON: OffsetDateTime = datetime!(2026-12-24 12:00 UTC);

    fn thing() -> Thing {
        Thing {
            id: "mossgate".to_owned(),
            name: "Mossgate".to_owned(),
            command: None,
            url: None,
            tell: vec!["mira".to_owned()],
        }
    }

    fn watch(answers: &[Answer]) -> Watch {
        let mut watch = Watch::default();
        for (n, answer) in answers.iter().enumerate() {
            let now = NOON + time::Duration::minutes(n as i64);
            watch.looked(Some(answer.clone()), now, time::Duration::MINUTE);
        }
        watch
    }

    fn nodes(message: &Message) -> &[WidgetNode] {
        let card = message.components.iter().find_map(|c| match c {
            ComponentDto::Card(card) => Some(&card.content[..]),
            _ => None,
        });
        card.expect("a card")
    }

    fn has_button(message: &Message) -> bool {
        let button = |c: &ComponentDto| matches!(c, ComponentDto::Button(_));
        message.components.iter().any(button)
    }

    #[test]
    fn it_names_people_until_someone_is_on_it() {
        let mut watch = watch(&[Answer::plain(State::Up), Answer::plain(State::Down)]);
        let down = message(&thing(), &watch, true);
        assert_eq!(down.body, "**Mossgate** is down. @mira");
        assert!(has_button(&down));

        let me = UserId::new();
        watch.take_on(me);
        let taken = message(&thing(), &watch, true);
        assert_eq!(taken.body, "**Mossgate** is down.");
        let on_it = |n: &WidgetNode| matches!(n, WidgetNode::People { ids, .. } if *ids == [me]);
        assert!(nodes(&taken).iter().any(on_it));
    }

    #[test]
    fn once_it_is_well_it_says_for_how_long_it_was_not() {
        let up = Answer::plain(State::Up);
        let well = message(&thing(), &watch(std::slice::from_ref(&up)), true);
        assert_eq!(well.body, "**Mossgate** is up.");
        assert!(!has_button(&well));
        assert!(
            !nodes(&well)
                .iter()
                .any(|n| matches!(n, WidgetNode::Text { .. }))
        );

        let down = Answer::plain(State::Down);
        let back = message(&thing(), &watch(&[up.clone(), down, up]), true);
        let said = |n: &WidgetNode| matches!(n, WidgetNode::Text { text, .. } if text == "It was down for 1 minute.");
        assert!(nodes(&back).iter().any(said), "{:?}", nodes(&back));
    }

    #[test]
    fn the_sources_words_name_nobody_and_hide_nothing() {
        assert_eq!(
            plain("hi @everyone *now*", 99).unwrap(),
            "hi ＠everyone ＊now＊"
        );
        assert_eq!(plain("a\u{200b}b\n\tc", 99).unwrap(), "ab c");
        assert_eq!(plain("abc def", 4).unwrap(), "abc");
        assert_eq!(plain(" \u{feff}\n", 99), None);
    }

    #[test]
    fn it_can_do_without_the_sources_words() {
        let mut full = Answer::plain(State::Trouble);
        full.why = Some("The disk is full.".to_owned());
        full.rows = vec![Row {
            title: "Disk".to_owned(),
            value: "32 of 32 MB".to_owned(),
        }];
        let watch = watch(&[full]);
        assert_eq!(nodes(&message(&thing(), &watch, true)).len(), 4);
        assert_eq!(nodes(&message(&thing(), &watch, false)).len(), 2);
    }
}
