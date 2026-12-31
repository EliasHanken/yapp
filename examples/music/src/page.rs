//! What people see: the card in the room's chat, and the page beside a chat.

use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::types::RowIcon;
use yapp_bot::{Card, Message, PanelPage, Row};

use crate::jukebox::{Now, Shown};

/// What the buttons are called ([`yapp_bot::Bot::button`]).
pub const PAUSE: &str = "pause";
pub const RESUME: &str = "resume";
pub const SKIP: &str = "skip";
pub const CHOOSE: &str = "choose";

/// How much of the queue is shown.
const NEXT: usize = 8;

/// The one message in a room's chat that shows how it is.
pub fn card(shown: &Shown) -> Message {
    let mut card = Card::new();
    let message = match &shown.now {
        Some(now) => {
            card = card.heading(now.chosen.tune.title());
            if let Some(more) = now.said.as_deref().or(now.chosen.tune.artist()) {
                card = card.text(more);
            }
            card = card.text(how(now));
            let message = Message::text(format!("Plays {}.", now.chosen.tune.title()));
            match now.paused {
                true => message.primary(RESUME, "Play"),
                false => message.primary(PAUSE, "Pause"),
            }
            .button(skip(now), "Skip")
        }
        None => Message::text("Nothing plays now. Write /play to begin."),
    };
    if !shown.next.is_empty() {
        let next = shown.next.iter().take(NEXT);
        card = card.divider().list(next.map(|chosen| name(&chosen.tune)));
        if let Some(more) = more(shown) {
            card = card.text(more);
        }
    }
    if let Some(trouble) = &shown.trouble {
        card = card.text(trouble);
    }
    message.card(card)
}

/// Skip, for this tune only: somebody else may have pressed it a moment before.
fn skip(now: &Now) -> String {
    format!("{SKIP}:{}", now.number)
}

fn name(tune: &crate::jukebox::Tune) -> String {
    match tune.artist() {
        Some(artist) => format!("{}, {artist}", tune.title()),
        None => tune.title(),
    }
}

fn how(now: &Now) -> &'static str {
    match (now.paused, now.listened) {
        (true, _) => "Paused",
        (false, true) => "Playing",
        (false, false) => "Press Listen in the call to hear it",
    }
}

fn more(shown: &Shown) -> Option<String> {
    let more = shown.next.len().saturating_sub(NEXT);
    (more > 0).then(|| format!("and {more} more"))
}

/// Something on the page that begins with a press: its row's id, name and note.
pub struct Choice {
    pub id: String,
    pub name: String,
    pub note: String,
}

/// The page beside a chat: what plays in `room`, what's next, and what there is.
pub fn page(room: &str, shown: Option<&Shown>, choices: &[Choice]) -> PanelPage {
    let mut page = PanelPage::new().heading(format!("Music in {room}"));
    match shown.and_then(|shown| shown.now.as_ref()) {
        Some(now) => {
            page = page
                .row(row(now, OffsetDateTime::now_utc()))
                .button(skip(now), "Skip");
        }
        None => page = page.text(format!("Nothing plays. Join {room} and choose something.")),
    }
    if let Some(trouble) = shown.and_then(|shown| shown.trouble.as_ref()) {
        page = page.small(trouble);
    }
    if let Some(shown) = shown.filter(|shown| !shown.next.is_empty()) {
        let next = shown.next.iter().take(NEXT).zip(1..);
        page = page
            .divider()
            .heading("Next")
            .rows(next.map(|(chosen, number)| {
                let row = Row::new(format!("next-{number}"))
                    .lead(number.to_string())
                    .title(chosen.tune.title());
                match chosen.tune.artist() {
                    Some(artist) => row.note(artist),
                    None => row,
                }
            }));
        if let Some(more) = more(shown) {
            page = page.small(more);
        }
    }
    if !choices.is_empty() {
        page = page
            .divider()
            .heading("Choose")
            .rows(choices.iter().map(|choice| {
                Row::new(&choice.id)
                    .icon(RowIcon::Music)
                    .title(&choice.name)
                    .note(&choice.note)
                    .button(CHOOSE, "Play")
            }));
    }
    page
}

fn row(now: &Now, at: OffsetDateTime) -> Row {
    let row = Row::new("now")
        .icon(RowIcon::Music)
        .title(now.chosen.tune.title());
    let row = match now.said.as_deref().or(now.chosen.tune.artist()) {
        Some(more) => row.note(format!("{more} · {}", how(now))),
        None => row.note(how(now)),
    };
    let row = match (now.length, now.paused || !now.listened) {
        (Some(length), true) => row
            .bar(millis(now.position), millis(length))
            .value(clock(now.position)),
        (Some(length), false) => row.runs(at - now.position, at - now.position + length),
        (None, _) => row,
    };
    match now.paused {
        true => row.primary(RESUME, "Play"),
        false => row.primary(PAUSE, "Pause"),
    }
}

fn millis(time: Duration) -> u64 {
    time.as_millis() as u64
}

/// "3:07".
fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use yapp_bot::types::UserId;

    use super::*;
    use crate::jukebox::{Chosen, Tune};
    use crate::library::Song;

    fn chosen(title: &str) -> Chosen {
        let song = Song {
            title: title.into(),
            artist: Some("The Harbour Lights".into()),
            folder: None,
            path: "secret/place.mp3".into(),
        };
        let tune = Tune::Song(Arc::new(song));
        Chosen {
            tune,
            by: UserId::new(),
        }
    }

    fn shown(paused: bool, next: usize) -> Shown {
        let now = Now {
            number: 7,
            chosen: chosen("Paper lanterns"),
            said: None,
            length: Some(Duration::from_secs(200)),
            position: Duration::from_secs(67),
            paused,
            listened: true,
        };
        let next = (0..next).map(|n| chosen(&format!("Song {n}"))).collect();
        Shown {
            now: Some(now),
            next,
            trouble: None,
        }
    }

    #[test]
    fn the_card_has_what_can_be_done_now_and_where_nothing_is() {
        let says = |shown: &Shown| format!("{:?}", card(shown));
        let playing = says(&shown(false, 0));
        assert!(
            playing.contains("\"Pause\"") && playing.contains("\"Skip\""),
            "{playing}"
        );
        let paused = says(&shown(true, 12));
        assert!(
            paused.contains("\"Play\"") && paused.contains("and 4 more"),
            "{paused}"
        );
        assert!(
            !paused.contains("secret"),
            "a file's place is nobody's business"
        );
        let nothing = Shown {
            now: None,
            next: Vec::new(),
            trouble: None,
        };
        assert!(!says(&nothing).contains("Button"));
    }

    #[test]
    fn the_page_is_one_that_can_be_shown() {
        let choice = Choice {
            id: "folder-0".into(),
            name: "Calm".into(),
            note: "4 songs".into(),
        };
        let choices = [choice];
        for shown in [None, Some(shown(true, 0)), Some(shown(false, 100))] {
            let page = page("Lounge", shown.as_ref(), &choices);
            assert_eq!(page.problems(), []);
        }
        assert_eq!(clock(Duration::from_secs(187)), "3:07");
    }
}
