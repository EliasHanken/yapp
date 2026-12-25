//! Who's ahead in a channel this month, and who won last month.
//!
//! Each channel has its own scores: the bot can't tell which channels are private, and a
//! list for the whole workspace would show who plays in those, and when. Nothing older than
//! last month is kept.

use serde::{Deserialize, Serialize};
use time::{Date, Month, OffsetDateTime};
use yapp_bot::types::{ChannelId, MessageId, UserId};
use yapp_bot::{Card, Message};

use super::game::Outcome;

/// How many people the list shows.
pub const SHOWN: usize = 10;
/// How many are kept a channel: what fits one stored value.
const MOST: usize = 200;
/// The last games counted, so none counts twice after a restart: more than can be on
/// messages at once.
const COUNTED: usize = 32;

/// A month of a year, in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct When(i32, u8);

impl When {
    pub fn of(now: OffsetDateTime) -> When {
        When::on(now.to_offset(time::UtcOffset::UTC).date())
    }

    pub fn on(day: Date) -> When {
        When(day.year(), day.month().into())
    }

    pub fn before(self) -> When {
        match self {
            When(year, 1) => When(year - 1, 12),
            When(year, month) => When(year, month - 1),
        }
    }

    pub fn name(self) -> String {
        Month::try_from(self.1).map_or_else(|_| "This month".to_owned(), |m| m.to_string())
    }
}

/// One person's points this month, and how many games they won.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Row(UserId, u32, u32);

/// Where someone stands: as many points and wins, the same place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub place: usize,
    pub who: UserId,
    pub points: u32,
    pub wins: u32,
}

/// One channel's scores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scores {
    month: When,
    rows: Vec<Row>,
    /// Last month's first place.
    champions: Vec<UserId>,
    counted: Vec<(MessageId, u32)>,
}

impl Scores {
    pub fn new(now: OffsetDateTime) -> Scores {
        Scores {
            month: When::of(now),
            rows: Vec::new(),
            champions: Vec::new(),
            counted: Vec::new(),
        }
    }

    /// Start the month `now` is in, if it's another one.
    pub fn turn(&mut self, now: OffsetDateTime) {
        let month = When::of(now);
        if month <= self.month {
            return;
        }
        let best = self.rows.iter().map(|r| r.1).max().filter(|best| *best > 0);
        let first = self.rows.iter().filter(|r| Some(r.1) == best).map(|r| r.0);
        self.champions = match month.before() == self.month {
            true => first.take(SHOWN).collect(),
            false => Vec::new(),
        };
        self.rows.clear();
        self.month = month;
    }

    /// Count a game on `message`, once. Whether it was new.
    pub fn count(&mut self, message: MessageId, outcome: &Outcome) -> bool {
        let game = (message, outcome.round);
        if self.counted.contains(&game) {
            return false;
        }
        self.counted.push(game);
        let old = self.counted.len().saturating_sub(COUNTED);
        self.counted.drain(..old);
        for got in outcome.points.iter().filter(|p| p.points > 0) {
            match self.rows.iter_mut().find(|r| r.0 == got.who) {
                Some(row) => {
                    row.1 += got.points;
                    row.2 += u32::from(got.won);
                }
                None => self.rows.push(Row(got.who, got.points, u32::from(got.won))),
            }
        }
        self.rows.sort_by_key(|r| std::cmp::Reverse((r.1, r.2)));
        self.rows.truncate(MOST);
        true
    }

    /// Those the list may show, to ask who can still see the channel.
    pub fn people(&self) -> Vec<UserId> {
        let shown = self.rows.iter().take(MOST / 4).map(|r| r.0);
        let mut people: Vec<UserId> = shown.chain(self.champions.iter().copied()).collect();
        people.sort_unstable();
        people.dedup();
        people
    }

    /// The month these are of.
    pub fn month(&self) -> When {
        self.month
    }

    /// Everyone of `there` with points this month, the first first.
    pub fn places(&self, there: &[UserId]) -> Vec<Place> {
        let rows: Vec<&Row> = self.rows.iter().filter(|r| there.contains(&r.0)).collect();
        let places = rows.iter().map(|row| Place {
            place: 1 + rows.iter().filter(|r| (r.1, r.2) > (row.1, row.2)).count(),
            who: row.0,
            points: row.1,
            wins: row.2,
        });
        places.collect()
    }

    /// Those of `there` who won last month.
    pub fn champions(&self, there: &[UserId]) -> Vec<UserId> {
        let champions = self.champions.iter().filter(|c| there.contains(c));
        champions.copied().collect()
    }

    /// The list as a message, naming only `there`; none if there's nobody on it.
    pub fn message(&self, there: &[UserId]) -> Option<Message> {
        let (rows, champions) = (self.places(there), self.champions(there));
        if rows.is_empty() && champions.is_empty() {
            return None;
        }
        let card = rows.iter().take(SHOWN).fold(Card::new(), |card, of| {
            let (points, wins) = (counted(of.points, "point"), counted(of.wins, "win"));
            card.people(format!("{}. {points}, {wins}", of.place), [of.who])
        });
        let card = match champions.is_empty() {
            true => card,
            false => card
                .divider()
                .people(format!("Won {}", self.month.before().name()), champions),
        };
        let text = match rows.len() {
            0 => format!(
                "{} is wide open here: nobody has scored yet.",
                self.month.name()
            ),
            n => format!(
                "{}'s scores in this channel: {} so far.",
                self.month.name(),
                match n {
                    1 => "1 person".to_owned(),
                    n => format!("{n} people"),
                }
            ),
        };
        let how = "A duel won is 3 points, a draw 1. A quiz gives 3, 2 and 1.";
        Some(Message::text(text).card(card).note(how))
    }
}

/// "1 point", "3 points".
pub fn counted(n: u32, unit: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{plural}")
}

/// Which channels have scores, and the last month each was played in: what to forget.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channels(Vec<(ChannelId, When)>);

impl Channels {
    /// `channel` was played in at `now`. Whether that's news, and the channels whose scores
    /// are too old to keep.
    pub fn played(&mut self, channel: ChannelId, now: OffsetDateTime) -> (bool, Vec<ChannelId>) {
        let month = When::of(now);
        let news = !self.0.contains(&(channel, month));
        if !news {
            return (false, Vec::new());
        }
        self.0.retain(|(c, _)| *c != channel);
        self.0.push((channel, month));
        let (keep, old) = std::mem::take(&mut self.0)
            .into_iter()
            .partition(|(_, last)| *last >= month.before());
        self.0 = keep;
        (
            true,
            old.into_iter().map(|(c, _): (ChannelId, When)| c).collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;
    use yapp_bot::types::{ComponentDto, WidgetNode};

    use super::super::game::Points;
    use super::*;

    const DECEMBER: OffsetDateTime = datetime!(2026-12-22 18:00 UTC);
    const JANUARY: OffsetDateTime = datetime!(2027-01-01 00:00 UTC);
    const FEBRUARY: OffsetDateTime = datetime!(2027-02-03 00:00 UTC);

    fn game(round: u32, points: &[(UserId, u32)]) -> Outcome {
        let best = points.iter().map(|p| p.1).max();
        let points = points.iter().map(|(who, points)| Points {
            who: *who,
            points: *points,
            won: Some(*points) == best,
        });
        Outcome {
            round,
            points: points.collect(),
        }
    }

    /// Each group of people on the card: its label, and how many.
    fn groups(message: &Message) -> Vec<(String, Vec<UserId>)> {
        let cards = message.components.iter().filter_map(|c| match c {
            ComponentDto::Card(card) => Some(&card.content),
            _ => None,
        });
        cards
            .flatten()
            .filter_map(|n| match n {
                WidgetNode::People { label, ids } => {
                    Some((label.clone().unwrap_or_default(), ids.clone()))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn each_game_counts_once() {
        let (ada, bo, card) = (UserId::new(), UserId::new(), MessageId::new());
        let mut scores = Scores::new(DECEMBER);
        assert!(scores.count(card, &game(1, &[(ada, 3), (bo, 0)])));
        assert!(!scores.count(card, &game(1, &[(ada, 3), (bo, 0)])));
        assert!(scores.count(card, &game(2, &[(ada, 1), (bo, 3)])));
        let Some(shown) = scores.message(&[ada, bo]) else {
            panic!("someone scored")
        };
        assert_eq!(
            shown.body,
            "December's scores in this channel: 2 people so far."
        );
        assert_eq!(
            groups(&shown),
            [
                ("1. 4 points, 1 win".to_owned(), vec![ada]),
                ("2. 3 points, 1 win".to_owned(), vec![bo]),
            ]
        );
    }

    #[test]
    fn a_new_month_starts_at_nothing_and_names_who_won_the_last() {
        let (ada, bo) = (UserId::new(), UserId::new());
        let mut scores = Scores::new(DECEMBER);
        scores.count(MessageId::new(), &game(1, &[(ada, 3), (bo, 1)]));
        let mut later = scores.clone();
        scores.turn(DECEMBER);
        assert_eq!(scores.rows.len(), 2);
        scores.turn(JANUARY);
        let Some(shown) = scores.message(&[ada, bo]) else {
            panic!("December had a winner")
        };
        assert!(shown.body.starts_with("January is wide open"));
        assert_eq!(groups(&shown), [("Won December".to_owned(), vec![ada])]);
        // A month without a game in between: nobody won that.
        later.turn(FEBRUARY);
        assert_eq!(later.message(&[ada, bo]), None);
    }

    #[test]
    fn who_cant_see_the_channel_any_more_isnt_shown() {
        let (ada, bo) = (UserId::new(), UserId::new());
        let mut scores = Scores::new(DECEMBER);
        scores.count(MessageId::new(), &game(1, &[(ada, 3), (bo, 1)]));
        assert_eq!(scores.people().len(), 2);
        let shown = scores.message(&[bo]).map(|m| groups(&m));
        assert_eq!(
            shown,
            Some(vec![("1. 1 point, 0 wins".to_owned(), vec![bo])])
        );
        assert_eq!(scores.message(&[]), None);
    }

    #[test]
    fn however_many_play_it_fits_one_stored_value_and_one_question() {
        let mut scores = Scores::new(DECEMBER);
        for n in 0..300 {
            scores.count(MessageId::new(), &game(n, &[(UserId::new(), 1_000_000)]));
        }
        let kept = serde_json::to_string(&scores).unwrap_or_default();
        assert!((1..16 * 1024).contains(&kept.len()), "{}", kept.len());
        assert!(scores.people().len() <= 100, "as many as `readers` takes");
    }

    #[test]
    fn scores_of_a_channel_nobody_plays_in_are_forgotten() {
        let (one, two) = (ChannelId::new(), ChannelId::new());
        let mut channels = Channels::default();
        assert_eq!(channels.played(one, DECEMBER), (true, vec![]));
        assert_eq!(channels.played(one, DECEMBER), (false, vec![]));
        assert_eq!(channels.played(two, JANUARY), (true, vec![]));
        assert_eq!(channels.played(two, FEBRUARY), (true, vec![one]));
    }
}
