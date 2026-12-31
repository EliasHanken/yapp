//! The standup board: who has checked in today, per channel, and the widget and the
//! message's card that show it. Pure (the day is passed in), so it's tested without a clock or a server.
//!
//! Kept in memory: a restart starts the day's list over. A real bot would keep it in its
//! own database; the demo stays small.

use std::collections::HashMap;

use time::{Date, OffsetDateTime};
use yapp_bot::types::{ButtonStyle, ChannelId, MessageId, UserId, WidgetNode};
use yapp_bot::{Card, Message};

/// The widget's id, as the manifest declares it.
pub const WIDGET: &str = "standup";
/// The check-in button's route.
pub const CHECK_IN: &str = "check-in";
/// The most people a card shows in one group.
const SHOWN: usize = 50;

/// Today's standup in each channel.
#[derive(Debug, Default)]
pub struct Boards {
    boards: HashMap<ChannelId, Board>,
}

/// One channel's standup for one day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    pub day: Date,
    /// Who checked in, first first.
    pub checked_in: Vec<(UserId, String)>,
    /// Who opened it and when, once someone used `/standup`.
    pub opening: Option<Opening>,
    /// The message that says so, whose card follows the board.
    pub message: Option<MessageId>,
}

/// Who opened a standup, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opening {
    pub who: String,
    pub at: OffsetDateTime,
}

/// Whether a standup was opened, or was open already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    New,
    AlreadyOpen,
}

/// Whether a check-in counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckedIn {
    New,
    Already,
}

impl Boards {
    /// Open `channel`'s standup for `day`; yesterday's list goes.
    pub fn open(&mut self, channel: ChannelId, day: Date) -> (Opened, &Board) {
        let mut opened = Opened::AlreadyOpen;
        let board = self
            .boards
            .entry(channel)
            .and_modify(|b| {
                if b.day != day {
                    *b = Board::new(day);
                    opened = Opened::New;
                }
            })
            .or_insert_with(|| {
                opened = Opened::New;
                Board::new(day)
            });
        (opened, board)
    }

    /// `channel`'s board, if it has one.
    pub fn board(&self, channel: ChannelId) -> Option<&Board> {
        self.boards.get(&channel)
    }

    /// Someone opened `channel`'s standup.
    pub fn opened(&mut self, channel: ChannelId, opening: Opening) {
        if let Some(board) = self.boards.get_mut(&channel) {
            board.opening = Some(opening);
        }
    }

    /// `message` is where `channel`'s standup was announced.
    pub fn announced(&mut self, channel: ChannelId, message: MessageId) {
        if let Some(board) = self.boards.get_mut(&channel) {
            board.message = Some(message);
        }
    }

    /// `message` is no longer there: `channel`'s standup goes on without it.
    pub fn message_gone(&mut self, channel: ChannelId, message: MessageId) {
        if let Some(board) = self.boards.get_mut(&channel)
            && board.message == Some(message)
        {
            board.message = None;
        }
    }

    /// `user` checks in to `channel`'s standup. The one that's open counts until someone
    /// opens the next, also after midnight: its message and widget are what they pressed.
    /// With none open, one is opened for `day`.
    pub fn check_in(
        &mut self,
        channel: ChannelId,
        day: Date,
        user: UserId,
        name: &str,
    ) -> (CheckedIn, &Board) {
        let board = self
            .boards
            .entry(channel)
            .or_insert_with(|| Board::new(day));
        if board.checked_in.iter().any(|(id, _)| *id == user) {
            return (CheckedIn::Already, board);
        }
        board.checked_in.push((user, name.to_owned()));
        (CheckedIn::New, board)
    }
}

impl Board {
    fn new(day: Date) -> Board {
        Board {
            day,
            checked_in: Vec::new(),
            opening: None,
            message: None,
        }
    }

    /// The message in the channel, if someone opened the standup: the count in words, and
    /// a card with when it opened, the bar and who is in.
    pub fn announcement(&self, people: usize) -> Option<Message> {
        let Opening { who, at } = self.opening.as_ref()?;
        let (done, max) = self.count(people);
        let here = self.checked_in.iter().take(SHOWN).map(|(id, _)| *id);
        let card = Card::new()
            .time("Opened", *at)
            .progress("Checked in", to_u32(done), to_u32(max))
            .people("Here", here);
        Some(
            Message::text(format!(
                "{who} opened today's standup: {done} of {max} checked in."
            ))
            .card(card)
            .primary(CHECK_IN, "Check in"),
        )
    }

    /// How many checked in, out of `people` (someone may have joined since they were
    /// counted: never past full).
    fn count(&self, people: usize) -> (usize, usize) {
        let done = self.checked_in.len();
        (done, people.max(done).max(1))
    }

    /// The widget: a heading with the day, who has checked in, a progress bar out of
    /// `people` (the workspace's members, not counting bots), and the button.
    pub fn widget(&self, people: usize) -> Vec<WidgetNode> {
        let (done, max) = self.count(people);
        let list = if self.checked_in.is_empty() {
            WidgetNode::text("Nobody has checked in yet.")
        } else {
            WidgetNode::List {
                items: self
                    .checked_in
                    .iter()
                    .map(|(_, name)| WidgetNode::text(name))
                    .collect(),
            }
        };
        vec![
            WidgetNode::Heading {
                text: format!("Standup · {}", day_name(self.day)),
            },
            list,
            WidgetNode::Progress {
                label: Some(format!("{done} of {max} checked in")),
                value: to_u32(done),
                max: to_u32(max),
            },
            WidgetNode::Button {
                custom_id: CHECK_IN.into(),
                label: "Check in".into(),
                style: ButtonStyle::Primary,
            },
        ]
    }
}

/// `Wed 16 Dec`.
pub fn day_name(day: Date) -> String {
    let weekday = day.weekday().to_string();
    let month = day.month().to_string();
    format!("{} {} {}", &weekday[..3], day.day(), &month[..3])
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Month;

    fn day(d: u8) -> Date {
        Date::from_calendar_date(2026, Month::December, d).unwrap()
    }

    #[test]
    fn a_standup_opens_once_a_day_and_starts_over_the_next() {
        let mut boards = Boards::default();
        let ch = ChannelId::new();
        assert_eq!(boards.open(ch, day(16)).0, Opened::New);
        assert_eq!(boards.open(ch, day(16)).0, Opened::AlreadyOpen);
        boards.check_in(ch, day(16), UserId::new(), "Alice");
        let (opened, board) = boards.open(ch, day(17));
        assert_eq!(opened, Opened::New);
        assert!(board.checked_in.is_empty(), "yesterday's list goes");
    }

    #[test]
    fn each_person_checks_in_once_and_channels_are_apart() {
        let mut boards = Boards::default();
        let (a, b) = (ChannelId::new(), ChannelId::new());
        let alice = UserId::new();
        assert_eq!(
            boards.check_in(a, day(16), alice, "Alice").0,
            CheckedIn::New
        );
        assert_eq!(
            boards.check_in(a, day(16), alice, "Alice").0,
            CheckedIn::Already
        );
        assert_eq!(
            boards.check_in(b, day(16), alice, "Alice").0,
            CheckedIn::New
        );
        let (_, board) = boards.check_in(a, day(16), UserId::new(), "Bob");
        let names: Vec<&str> = board.checked_in.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["Alice", "Bob"]);
    }

    #[test]
    fn a_standup_counts_past_midnight_until_the_next_is_opened() {
        let mut boards = Boards::default();
        let ch = ChannelId::new();
        let alice = UserId::new();
        let message = MessageId::new();
        boards.open(ch, day(16));
        boards.announced(ch, message);
        let (checked, board) = boards.check_in(ch, day(17), alice, "Alice");
        assert_eq!(checked, CheckedIn::New);
        assert_eq!((board.day, board.message), (day(16), Some(message)));
        assert_eq!(
            boards.check_in(ch, day(17), alice, "Alice").0,
            CheckedIn::Already
        );

        assert_eq!(boards.open(ch, day(17)).0, Opened::New);
        let (checked, board) = boards.check_in(ch, day(17), alice, "Alice");
        assert_eq!((checked, board.day), (CheckedIn::New, day(17)));
    }

    #[test]
    fn the_widget_shows_the_day_the_names_the_progress_and_the_button() {
        let mut boards = Boards::default();
        let ch = ChannelId::new();
        let (_, board) = boards.check_in(ch, day(16), UserId::new(), "Alice");
        let nodes = board.widget(4);
        assert_eq!(
            nodes[0],
            WidgetNode::Heading {
                text: "Standup · Wed 16 Dec".into()
            }
        );
        assert_eq!(
            nodes[1],
            WidgetNode::List {
                items: vec![WidgetNode::text("Alice")]
            }
        );
        assert_eq!(
            nodes[2],
            WidgetNode::Progress {
                label: Some("1 of 4 checked in".into()),
                value: 1,
                max: 4
            }
        );
        assert!(matches!(&nodes[3], WidgetNode::Button { custom_id, .. } if custom_id == CHECK_IN));
    }

    #[test]
    fn the_announcement_says_it_in_words_and_shows_it_on_a_card() {
        let mut boards = Boards::default();
        let ch = ChannelId::new();
        boards.open(ch, day(16));
        assert_eq!(boards.board(ch).unwrap().announcement(4), None);
        let at = day(16).midnight().assume_utc();
        boards.opened(
            ch,
            Opening {
                who: "Alice".into(),
                at,
            },
        );
        let bob = UserId::new();
        let (_, board) = boards.check_in(ch, day(16), bob, "Bob");
        let said = board.announcement(4).unwrap();
        assert_eq!(
            said.body,
            "Alice opened today's standup: 1 of 4 checked in."
        );
        let card = Card::new()
            .time("Opened", at)
            .progress("Checked in", 1, 4)
            .people("Here", [bob]);
        let expected = Message::text(said.body.clone())
            .card(card)
            .primary(CHECK_IN, "Check in");
        assert_eq!(said, expected);
    }

    #[test]
    fn an_empty_board_says_so_and_never_divides_by_zero() {
        let mut boards = Boards::default();
        let (_, board) = boards.open(ChannelId::new(), day(16));
        let nodes = board.widget(0);
        assert!(matches!(&nodes[1], WidgetNode::Text { .. }));
        assert!(matches!(
            nodes[2],
            WidgetNode::Progress {
                value: 0,
                max: 1,
                ..
            }
        ));
    }
}
