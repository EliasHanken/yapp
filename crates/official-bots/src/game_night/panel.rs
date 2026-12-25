//! "Scores", the channel's panel: who's ahead this month, what was just played, and how the
//! daily puzzles went. It shows what the bot keeps for `/scores` and `/daily` and nothing
//! more. Games still on their message are what "just played" knows.
//!
//! People go as ids, never by name: who changed theirs or is gone shows right by itself.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use yapp_bot::types::{ChannelId, MessageId, RowIcon, UserId};
use yapp_bot::{Client, Error, Panel, PanelPage, Row};

use super::daily::{Daily, Latest};
use super::desk::{Desk, Kind};
use super::game::{Outcome, Points};
use super::scores::{Place, counted};
use super::words;
use crate::kit::server::{Server, Trouble};

/// As the manifest calls it.
const SCORES: &str = "scores";
/// A new month and a new day come without a game.
const EVERY: Duration = Duration::from_secs(30 * 60);
/// Games on the page that were just played.
const PLAYED: usize = 5;
/// Lines a daily puzzle gets, and the people on one line.
const LINES: usize = 6;

/// Says that something on a channel's page changed.
#[derive(Clone)]
pub struct News(mpsc::UnboundedSender<ChannelId>);

impl News {
    pub fn channel() -> (News, mpsc::UnboundedReceiver<ChannelId>) {
        let (news, heard) = mpsc::unbounded_channel();
        (News(news), heard)
    }

    pub fn of(&self, channel: ChannelId) {
        // Nobody listens once the bot is gone.
        let _ = self.0.send(channel);
    }
}

/// The panel, drawn from what `desk` and `daily` keep.
pub fn panel(desk: &Arc<Desk<Client>>, daily: &Arc<Daily<Client>>) -> Panel {
    let (desk, daily) = (Arc::clone(desk), Arc::clone(daily));
    let draw = move |_, channel| {
        let (desk, daily) = (Arc::clone(&desk), Arc::clone(&daily));
        async move {
            let page = page(&desk, &daily, channel).await;
            page.map_err(|trouble| Error::Network(format!("no scores just now: {trouble:?}")))
        }
    };
    Panel::new(SCORES, draw).every(EVERY)
}

/// Have `panel` drawn again wherever there's news, until dropped.
pub async fn keep(panel: Panel, mut news: mpsc::UnboundedReceiver<ChannelId>) {
    while let Some(channel) = news.recv().await {
        panel.changed(channel);
    }
}

pub async fn page<S: Server>(
    desk: &Desk<S>,
    daily: &Daily<S>,
    channel: ChannelId,
) -> Result<PanelPage, Trouble> {
    let mut played = desk.just_played(channel);
    let won = played.iter().flat_map(|(.., outcome)| winners(outcome));
    let won: Vec<UserId> = won.map(|p| p.who).collect();
    let (scores, there) = desk.standing(channel, won).await?;
    // Who can't read the channel any more isn't named, here either.
    played.retain_mut(|(.., outcome)| {
        let nobody_won = winners(outcome).next().is_none();
        outcome.points.retain(|p| there.contains(&p.who));
        nobody_won || winners(outcome).next().is_some()
    });
    let shown = Shown {
        month: scores.month().name(),
        places: scores.places(&there),
        last_month: scores.month().before().name(),
        champions: scores.champions(&there),
        played,
        again: desk.last_kind(channel),
        daily: daily.latest(channel).await?,
    };
    Ok(shown.page())
}

struct Shown {
    month: String,
    /// The first first.
    places: Vec<Place>,
    last_month: String,
    champions: Vec<UserId>,
    /// The last first.
    played: Vec<(MessageId, Kind, Outcome)>,
    /// What was played last, for the button to play it again.
    again: Option<Kind>,
    daily: Vec<Latest>,
}

impl Shown {
    fn page(self) -> PanelPage {
        let page = PanelPage::new().heading(&self.month);
        let page = self.standings(page);
        let (kind, start) = match self.again {
            Some(kind) => (kind, format!("Another {}", kind.word())),
            None => (Kind::Quiz, "Start a quiz".to_owned()),
        };
        let page = page
            .people(format!("Won {}", self.last_month), self.champions)
            .primary(format!("{}:{}", words::PLAY, kind.word()), start)
            .button(words::RULES, "The rules");
        let page = match self.played.is_empty() {
            true => page,
            false => page.heading("Just played"),
        };
        let played = self.played.iter().take(PLAYED);
        let page = page.rows(played.map(|(on, kind, outcome)| result(*on, *kind, outcome)));
        self.daily.into_iter().fold(page, |page, puzzle| {
            let page = page.heading(puzzle.title);
            let lines = puzzle.results.into_iter();
            (at_most(LINES, lines.collect()).into_iter())
                .fold(page, |page, (score, who)| page.people(score, who))
        })
    }

    fn standings(&self, page: PanelPage) -> PanelPage {
        let Some(best) = self.places.first() else {
            return page.text("Nobody has scored yet this month. The next game counts.");
        };
        let shown = &self.places[..self.places.len().min(super::scores::SHOWN)];
        let page = page.rows(shown.iter().map(|of| {
            Row::new(of.who.to_string())
                .lead(of.place.to_string())
                .person(of.who)
                .value(counted(of.points, "point"))
                .value_note(counted(of.wins, "win"))
                .bar(of.points.into(), best.points.into())
        }));
        match self.places.len() - shown.len() {
            0 => page,
            more => page.text(format!("And {more} more.")),
        }
    }
}

fn winners(outcome: &Outcome) -> impl Iterator<Item = &Points> {
    outcome.points.iter().filter(|p| p.won)
}

/// How the game on message `on` ended.
fn result(on: MessageId, kind: Kind, outcome: &Outcome) -> Row {
    let row = Row::new(format!("{on}-{}", outcome.round));
    let won: Vec<&Points> = winners(outcome).collect();
    let word = kind.word();
    match won.split_first() {
        Some((first, others)) => {
            let note = match others.len() {
                0 => format!("Won the {word}"),
                1 => format!("Won the {word}, with one more"),
                n => format!("Won the {word}, with {n} more"),
            };
            row.person(first.who)
                .note(note)
                .value(counted(first.points, "point"))
        }
        None => row
            .icon(RowIcon::Game)
            .title(format!("A {word} that nobody won")),
    }
}

/// `lines`, the last ones as one if there are more than `most`.
fn at_most(most: usize, mut lines: Vec<(String, Vec<UserId>)>) -> Vec<(String, Vec<UserId>)> {
    if lines.len() > most {
        let others = lines.split_off(most - 1);
        let others = others.into_iter().flat_map(|(_, who)| who).collect();
        lines.push(("Others".to_owned(), others));
    }
    lines
}

#[cfg(test)]
mod tests {
    use yapp_bot::types::WidgetNode;

    use super::*;

    fn people(n: usize) -> Vec<UserId> {
        (0..n).map(|_| UserId::new()).collect()
    }

    /// As full as a channel can make it.
    #[test]
    fn the_longest_page_can_be_shown() {
        let results = |n: usize| {
            let line = |i| (format!("{i}/99, {i} points, changed"), people(1));
            (0..n).map(line).collect()
        };
        let shown = Shown {
            month: "September".into(),
            places: (people(200).into_iter().zip(1..))
                .map(|(who, place)| Place {
                    place,
                    who,
                    points: u32::MAX,
                    wins: u32::MAX,
                })
                .collect(),
            last_month: "September".into(),
            champions: people(super::super::scores::SHOWN),
            played: (0..24)
                .map(|round| {
                    let points = people(9).into_iter().map(|who| Points {
                        who,
                        points: 3,
                        won: round % 2 == 0,
                    });
                    let points = points.collect();
                    (MessageId::new(), Kind::Quiz, Outcome { round, points })
                })
                .collect(),
            again: Some(Kind::Duel),
            daily: (0..3)
                .map(|_| Latest {
                    title: "x".repeat(200),
                    results: results(50),
                })
                .collect(),
        };
        let page = shown.page();
        assert_eq!(page.problems(), []);
        let blocks = page.into_request().content;
        let said = |text: &str| {
            blocks
                .iter()
                .any(|b| matches!(b, WidgetNode::Text { text: t, .. } if t == text))
        };
        assert!(said("And 190 more."));
    }
}
