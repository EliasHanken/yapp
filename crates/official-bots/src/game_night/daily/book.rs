//! One daily game in one channel: who had which score, and who's ahead this week and this
//! month.
//!
//! **Which day a puzzle is of** follows from its number: they go up by one a day. How far
//! the numbers are from the calendar ([`Count`]) is what more than half of those who pasted
//! in the last week say, so one person can't move everyone's day. One more or one less than
//! today's number counts too: the day begins at another time elsewhere, and yesterday's
//! result may come late. But within one day nobody gets further than one ahead, or someone
//! alone would play a month in an evening.
//!
//! Only the days that may still change are kept one by one; what's before is added up.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime, UtcOffset};
use yapp_bot::types::{ChannelId, MessageId, UserId};
use yapp_bot::{Card, Message};

use super::super::scores::{When, counted};
use super::paste::{Pasted, Score};

/// People kept a game and channel: what fits one stored value, and one group on a card.
pub const MOST: usize = 50;
/// How long the first result can be corrected.
const CHANGE_FOR: Duration = Duration::from_secs(10 * 60);
/// A card older than this is too far up: the next result gets a new one.
const CARD_FOR: Duration = Duration::from_secs(3 * 60 * 60);
/// How many days someone's number says which day it is.
const SAYS_FOR: i32 = 7;
/// Lines on a puzzle's card: of what a card holds, the rest is for last week's winner.
const LINES: usize = 24;

/// A day, in days since long ago (a Julian day, which also begins its weeks on Monday).
type Day = i32;

fn day(now: OffsetDateTime) -> Day {
    now.to_offset(UtcOffset::UTC).date().to_julian_day()
}

fn week(day: Day) -> i32 {
    day.div_euclid(7)
}

fn month(day: Day) -> When {
    Date::from_julian_day(day).map_or(When::on(Date::MIN), When::on)
}

/// How a game counts: its number less the day, and the tries it gives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Count(i32, u8);

impl Count {
    /// The same game, a day apart at most.
    fn is_near(self, other: Count) -> bool {
        self.1 == other.1 && (self.0 - other.0).abs() <= 1
    }
}

/// One result: the number, the tries, when it was first pasted, and whether it was
/// corrected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Had(i32, Option<u8>, i64, bool);

/// One person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Row {
    who: UserId,
    /// How their last paste counts, and the day it came.
    says: (Count, Day),
    /// Results of days that may still change.
    open: Vec<Had>,
    /// Points of the days before, by week and by month.
    weeks: Vec<(i32, u32)>,
    months: Vec<(When, u32)>,
}

/// A puzzle's card in the channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Posted {
    number: i32,
    message: MessageId,
    at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Book {
    channel: ChannelId,
    name: String,
    count: Count,
    /// What it was before it last changed by more than a day.
    before: Option<Count>,
    /// What it was when the day began: a day, and [`Count`]'s number.
    began: (Day, i32),
    /// The week someone alone last moved it up.
    rose: i32,
    rows: Vec<Row>,
    cards: Vec<Posted>,
    /// Puzzles up to this number are added up: they can't count again.
    closed: i32,
    /// The first puzzle played this week, whose card says who won the last.
    first: Option<(i32, i32)>,
}

/// Why a result doesn't count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    TooOld,
    /// The number is nowhere near what the others here have.
    AnotherDay,
    /// It's there already, the same.
    Same,
    /// Too late to change it.
    Stays,
    Full,
}

/// People with the same points: their place, the points, and who.
pub type Standing = (usize, u32, Vec<UserId>);

impl Book {
    pub fn new(channel: ChannelId, name: &str) -> Book {
        Book {
            channel,
            name: name.to_owned(),
            count: Count::default(),
            before: None,
            began: (0, 0),
            rose: 0,
            rows: Vec::new(),
            cards: Vec::new(),
            closed: 0,
            first: None,
        }
    }

    /// Whether this is about `name` in `channel`.
    pub fn is_of(&self, channel: ChannelId, name: &str) -> bool {
        self.channel == channel && self.name == name
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// `who` pasted a result. If it doesn't count, what it says about the day still does.
    pub fn paste(
        &mut self,
        who: UserId,
        pasted: &Pasted,
        now: OffsetDateTime,
    ) -> Result<(), Refused> {
        self.turn(now);
        let today = day(now);
        let Ok(number) = i32::try_from(pasted.number) else {
            return Err(Refused::AnotherDay);
        };
        let at = self.row(who, today)?;
        self.hear(at, Count(number - today, pasted.score.of), today);
        let behind = today + self.count.0 - number;
        let furthest = today + self.count.0.min(self.began.1) + 1;
        if pasted.score.of != self.count.1 || number > furthest || behind > SAYS_FOR {
            return Err(Refused::AnotherDay);
        }
        if behind > 1 || number <= self.closed {
            return Err(Refused::TooOld);
        }
        let open = &mut self.rows[at].open;
        let new = Had(number, pasted.score.tries, now.unix_timestamp(), false);
        match open.iter_mut().find(|r| r.0 == number) {
            None => open.push(new),
            Some(old) if old.1 == new.1 => return Err(Refused::Same),
            Some(old) if new.2 - old.2 >= CHANGE_FOR.as_secs() as i64 => {
                return Err(Refused::Stays);
            }
            Some(old) => (old.1, old.3) = (new.1, true),
        }
        let week = week(number - self.count.0);
        if self.first.is_none_or(|(last, _)| last < week) {
            self.first = Some((week, number));
        }
        Ok(())
    }

    /// Where `who`'s row is, a new one if there's room.
    fn row(&mut self, who: UserId, today: Day) -> Result<usize, Refused> {
        if let Some(at) = self.rows.iter().position(|r| r.who == who) {
            return Ok(at);
        }
        if self.rows.len() >= MOST {
            return Err(Refused::Full);
        }
        self.rows.push(Row {
            who,
            // Nothing yet: as if said long ago.
            says: (Count::default(), today - SAYS_FOR),
            open: Vec::new(),
            weeks: Vec::new(),
            months: Vec::new(),
        });
        Ok(self.rows.len() - 1)
    }

    /// The person in row `at` has a number that says `count`. If more than half of those
    /// who pasted lately say so, that's how it is.
    fn hear(&mut self, at: usize, count: Count, today: Day) {
        if self.began.0 != today {
            self.began = (today, self.count.0);
        }
        let (said, on) = self.rows[at].says;
        let lately = |on: Day| today - on < SAYS_FOR;
        // Someone who was right before and pastes an old one doesn't mean it's that day.
        // Unless that's how it was: then what came between was the slip.
        let old = count.1 == self.count.1 && count.0 < self.count.0 - 1;
        let back = self.before.is_some_and(|before| count.is_near(before));
        if old && !back && lately(on) && said.is_near(self.count) {
            return;
        }
        // Yesterday's and today's on one day: today's says it.
        let count = match on == today && said.is_near(count) {
            true => Count(count.0.max(said.0), count.1),
            false => count,
        };
        self.rows[at].says = (count, today);
        let near = count.is_near(self.count);
        let lately = self.rows.iter().filter(|r| lately(r.says.1));
        let (all, agree) = lately.fold((0, 0), |(all, agree), r| {
            let agrees = match near {
                true => r.says.0 == count,
                false => r.says.0.is_near(count),
            };
            (all + 1, agree + usize::from(agrees))
        });
        if agree * 2 <= all {
            return;
        }
        if near {
            // Up by one a day at most, and someone alone once a week: enough to be right
            // again after a late one, and too little to run ahead.
            let up = count.0 > self.count.0;
            let alone = agree == 1;
            if up && (count.0 > self.began.1 + 1 || (alone && self.rose == week(today))) {
                return;
            }
            if up && alone {
                self.rose = week(today);
            }
            self.count = count;
            return;
        }
        // What was pasted under the wrong numbers never happened.
        self.before = Some(self.count);
        self.count = count;
        self.began = (today, count.0);
        self.rows.iter_mut().for_each(|r| r.open.clear());
        self.cards.clear();
        self.closed = today + count.0 - 2;
        self.first = None;
    }

    /// Whether `pasted` is about a puzzle people here are on.
    pub fn is_on(&self, pasted: &Pasted, now: OffsetDateTime) -> bool {
        let today = day(now);
        i32::try_from(pasted.number)
            .is_ok_and(|number| Count(number - today, pasted.score.of).is_near(self.count))
    }

    /// Let time pass until `now`: add up the days that can't change any more, and forget
    /// what's older than last week and last month.
    pub fn turn(&mut self, now: OffsetDateTime) {
        let today = day(now);
        self.closed = self.closed.max(today + self.count.0 - 2);
        let (closed, count) = (self.closed, self.count);
        for row in &mut self.rows {
            for result in row.open.extract_if(.., |r| r.0 <= closed) {
                let day = result.0 - count.0;
                let points = result.points(count);
                add(&mut row.weeks, week(day), points);
                add(&mut row.months, month(day), points);
            }
            row.weeks.retain(|(w, _)| *w >= week(today) - 1);
            row.months.retain(|(m, _)| *m >= month(today).before());
        }
        self.cards.retain(|c| c.number > closed);
        // Nothing left of someone but what they said about the day, long ago.
        self.rows.retain(|r| {
            let nothing = r.open.is_empty() && r.weeks.is_empty() && r.months.is_empty();
            !nothing || today - r.says.1 < SAYS_FOR
        });
    }

    /// Forget everyone but `there`: the others left the channel.
    pub fn keep_only(&mut self, there: &[UserId]) {
        self.rows.retain(|r| there.contains(&r.who));
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Everyone with a result, to ask who can still see the channel.
    pub fn people(&self) -> Vec<UserId> {
        self.rows.iter().map(|r| r.who).collect()
    }

    /// The card with puzzle `number`, if it isn't too far up.
    pub fn card(&self, number: i32, now: OffsetDateTime) -> Option<MessageId> {
        let recent = |c: &&Posted| now.unix_timestamp() - c.at < CARD_FOR.as_secs() as i64;
        let mut cards = self.cards.iter().filter(recent);
        cards.find(|c| c.number == number).map(|c| c.message)
    }

    /// The card with puzzle `number`, however far up.
    pub fn any_card(&self, number: i32) -> Option<MessageId> {
        let mut cards = self.cards.iter();
        cards.find(|c| c.number == number).map(|c| c.message)
    }

    /// The card posted last, of the puzzles that may still change, and its number.
    pub fn last_card(&self) -> Option<(i32, MessageId)> {
        let last = self.cards.iter().max_by_key(|c| c.at);
        last.map(|c| (c.number, c.message))
    }

    /// Puzzle `number` is on `message` now, or on none.
    pub fn set_card(&mut self, number: i32, message: Option<MessageId>, now: OffsetDateTime) {
        self.cards.retain(|c| c.number != number);
        self.cards.extend(message.map(|message| Posted {
            number,
            message,
            at: now.unix_timestamp(),
        }));
    }

    /// The last puzzle someone of `there` has a result of that may still change.
    pub fn latest(&self, there: &[UserId]) -> Option<i32> {
        let rows = self.rows.iter().filter(|r| there.contains(&r.who));
        rows.flat_map(|r| &r.open).map(|r| r.0).max()
    }

    /// The results of puzzle `number`, the best first: each score, and who of `there` had
    /// it.
    pub fn results(&self, number: i32, there: &[UserId]) -> Vec<(String, Vec<UserId>)> {
        let mut by_score: BTreeMap<(u8, bool), Vec<UserId>> = BTreeMap::new();
        for row in self.rows.iter().filter(|r| there.contains(&r.who)) {
            for result in row.open.iter().filter(|r| r.0 == number) {
                let tries = result.1.unwrap_or(u8::MAX);
                by_score.entry((tries, result.3)).or_default().push(row.who);
            }
        }
        let lines = by_score.into_iter().map(|((tries, changed), who)| {
            let score = self.score((tries < u8::MAX).then_some(tries));
            let points = match score.points() {
                0 => "no points".to_owned(),
                n => counted(n, "point"),
            };
            let changed = if changed { ", changed" } else { "" };
            (format!("{score}, {points}{changed}"), who)
        });
        lines.collect()
    }

    fn score(&self, tries: Option<u8>) -> Score {
        Score {
            tries,
            of: self.count.1,
        }
    }

    /// Who's ahead in the week `now` is in.
    pub fn this_week(&self, there: &[UserId], now: OffsetDateTime) -> Vec<Standing> {
        self.week(week(day(now)), there)
    }

    pub fn last_week(&self, there: &[UserId], now: OffsetDateTime) -> Option<Standing> {
        self.week(week(day(now)) - 1, there).into_iter().next()
    }

    /// Who's ahead in the month `now` is in.
    pub fn this_month(&self, there: &[UserId], now: OffsetDateTime) -> Vec<Standing> {
        let this = month(day(now));
        self.standings(there, |r| &r.months, this, month)
    }

    fn week(&self, which: i32, there: &[UserId]) -> Vec<Standing> {
        self.standings(there, |r| &r.weeks, which, week)
    }

    /// Those of `there` with points in the time `which`, the first first; who has as many
    /// shares a place.
    fn standings<T: PartialEq>(
        &self,
        there: &[UserId],
        kept: impl Fn(&Row) -> &Vec<(T, u32)>,
        which: T,
        of: impl Fn(Day) -> T,
    ) -> Vec<Standing> {
        let mut by_points: BTreeMap<u32, Vec<UserId>> = BTreeMap::new();
        for row in self.rows.iter().filter(|r| there.contains(&r.who)) {
            let before = kept(row).iter().filter(|(t, _)| *t == which).map(|k| k.1);
            let open = row.open.iter().filter(|r| of(r.0 - self.count.0) == which);
            let points = before.sum::<u32>() + open.map(|r| r.points(self.count)).sum::<u32>();
            if points > 0 {
                by_points.entry(points).or_default().push(row.who);
            }
        }
        let mut place = 1;
        let standings = by_points.into_iter().rev().map(|(points, who)| {
            let standing = (place, points, who);
            place += standing.2.len();
            standing
        });
        standings.collect()
    }

    /// Puzzle `number` as a message, naming only `there`.
    pub fn message(&self, number: i32, there: &[UserId]) -> Message {
        let mut results = self.results(number, there);
        let people: usize = results.iter().map(|(_, who)| who.len()).sum();
        let best = self.best(number, there);
        let best = best.map_or(String::new(), |best| format!(", best {best}"));
        let people = match people {
            1 => "1 person".to_owned(),
            n => format!("{n} people"),
        };
        let text = format!("{} {number}: {people} so far{best}.", self.name);
        if results.len() > LINES {
            let others = results.split_off(LINES - 1);
            let others = others.into_iter().flat_map(|(_, who)| who).collect();
            results.push(("Others".to_owned(), others));
        }
        let card =
            (results.into_iter()).fold(Card::new(), |card, (score, who)| card.people(score, who));
        let week = week(number - self.count.0);
        let winners = match self.first == Some((week, number)) {
            true => self.week(week - 1, there).into_iter().next(),
            false => None,
        };
        let card = match winners {
            Some((_, points, who)) => card.divider().people(won_last_week(points), who),
            None => card,
        };
        Message::text(text)
            .card(card)
            .note("As pasted, nobody checks it. Add yours: /daily and your result.")
    }

    fn best(&self, number: i32, there: &[UserId]) -> Option<Score> {
        let rows = self.rows.iter().filter(|r| there.contains(&r.who));
        let results = rows.flat_map(|r| &r.open).filter(|r| r.0 == number);
        let tries = results.filter_map(|r| r.1).min()?;
        Some(self.score(Some(tries)))
    }
}

pub fn won_last_week(points: u32) -> String {
    format!("Won last week with {}", counted(points, "point"))
}

impl Had {
    fn points(&self, count: Count) -> u32 {
        let (tries, of) = (self.1, count.1);
        Score { tries, of }.points()
    }
}

/// `points` more in the time `which`.
fn add<T: PartialEq>(kept: &mut Vec<(T, u32)>, which: T, points: u32) {
    match kept.iter_mut().find(|(t, _)| *t == which) {
        Some((_, sum)) => *sum += points,
        None if points > 0 => kept.push((which, points)),
        None => {}
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use time::macros::datetime;
    use yapp_bot::types::{ComponentDto, WidgetNode};

    use super::super::paste::{MOST_TRIES, NAME_CHARS};
    use super::*;

    /// A Wednesday.
    const NOW: OffsetDateTime = datetime!(2026-12-23 18:00 UTC);
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    const MINUTE: Duration = Duration::from_secs(60);

    fn book() -> Book {
        Book::new(ChannelId::new(), "Somegame")
    }

    fn result(number: u32, tries: impl Into<Option<u8>>) -> Pasted {
        let score = Score {
            tries: tries.into(),
            of: 6,
        };
        Pasted {
            name: "Somegame".into(),
            number,
            score,
        }
    }

    fn some<const N: usize>() -> [UserId; N] {
        std::array::from_fn(|_| UserId::new())
    }

    /// The groups of people on the card.
    fn groups(message: &Message) -> Vec<(String, Vec<UserId>)> {
        let cards = message.components.iter().filter_map(|c| match c {
            ComponentDto::Card(card) => Some(&card.content),
            _ => None,
        });
        let nodes = cards.flatten().filter_map(|n| match n {
            WidgetNode::People { label, ids } => Some((label.clone().unwrap(), ids.clone())),
            _ => None,
        });
        nodes.collect()
    }

    #[test]
    fn a_card_says_who_had_what_the_best_first() {
        let [ada, bo, cy, di] = some();
        let mut book = book();
        for (who, tries) in [(ada, Some(4)), (bo, None), (cy, Some(3)), (di, Some(4))] {
            assert_eq!(book.paste(who, &result(100, tries), NOW), Ok(()));
        }
        let shown = book.message(100, &[ada, bo, cy, di]);
        assert_eq!(shown.body, "Somegame 100: 4 people so far, best 3/6.");
        assert_eq!(
            groups(&shown),
            [
                ("3/6, 4 points".to_owned(), vec![cy]),
                ("4/6, 3 points".to_owned(), vec![ada, di]),
                ("X/6, no points".to_owned(), vec![bo]),
            ]
        );
        // Who left or can't see the channel isn't counted or named.
        let shown = book.message(100, &[bo]);
        assert_eq!(shown.body, "Somegame 100: 1 person so far.");
        assert_eq!(groups(&shown).len(), 1);
    }

    #[test]
    fn a_result_can_be_corrected_for_ten_minutes_and_says_so() {
        let [ada] = some();
        let mut book = book();
        book.paste(ada, &result(100, 4), NOW).unwrap();
        assert_eq!(book.paste(ada, &result(100, 4), NOW), Err(Refused::Same));
        assert_eq!(book.paste(ada, &result(100, 3), NOW + 9 * MINUTE), Ok(()));
        let label = |book: &Book| groups(&book.message(100, &[ada]))[0].0.clone();
        assert_eq!(label(&book), "3/6, 4 points, changed");
        // The ten minutes don't start over.
        let late = book.paste(ada, &result(100, 1), NOW + 10 * MINUTE);
        assert_eq!(late, Err(Refused::Stays));
        assert_eq!(label(&book), "3/6, 4 points, changed");
    }

    #[test]
    fn yesterdays_counts_and_older_doesnt() {
        let [ada, bo] = some();
        let mut book = book();
        book.paste(ada, &result(100, 4), NOW).unwrap();
        assert_eq!(book.paste(bo, &result(100, 4), NOW), Ok(()));
        assert_eq!(book.paste(bo, &result(99, 2), NOW), Ok(()));
        assert_eq!(book.paste(bo, &result(98, 1), NOW), Err(Refused::TooOld));
        assert_eq!(
            book.paste(ada, &result(101, 1), NOW),
            Ok(()),
            "further east"
        );
        let next = NOW + DAY;
        assert_eq!(book.paste(ada, &result(100, 1), next), Err(Refused::Stays));
        assert_eq!(book.paste(bo, &result(99, 1), next), Err(Refused::TooOld));
        assert_eq!(
            book.this_week(&[ada, bo], next),
            [(1, 9, vec![ada]), (2, 8, vec![bo])]
        );
    }

    /// Alone, an old puzzle isn't today's either, though nobody else says what is.
    #[test]
    fn alone_an_old_one_doesnt_count_but_the_first_was_maybe_old() {
        let [ada] = some();
        let mut book = book();
        book.paste(ada, &result(100, 4), NOW).unwrap();
        assert_eq!(book.paste(ada, &result(95, 1), NOW), Err(Refused::TooOld));
        assert_eq!(book.paste(ada, &result(101, 4), NOW + DAY), Ok(()));
        // The first was an old one: today's puts it right.
        let mut book = self::book();
        book.paste(ada, &result(60, 1), NOW).unwrap();
        assert_eq!(book.paste(ada, &result(100, 4), NOW), Ok(()));
        assert_eq!(book.this_week(&[ada], NOW), [(1, 3, vec![ada])]);
    }

    #[test]
    fn of_two_neither_moves_the_day() {
        let [ada, bo] = some();
        let mut book = book();
        book.paste(ada, &result(100, 4), NOW).unwrap();
        for far in [9_999_999, 5000, 110, 102] {
            let far = book.paste(bo, &result(far, 1), NOW);
            assert_eq!(far, Err(Refused::AnotherDay));
        }
        assert_eq!(book.paste(ada, &result(101, 4), NOW + DAY), Ok(()));
        assert_eq!(book.paste(bo, &result(101, 3), NOW + DAY), Ok(()));
        // A step at a time doesn't do it either.
        for step in 1..5u32 {
            let now = NOW + DAY * (1 + step);
            let _ = book.paste(bo, &result(101 + 2 * step, 1), now);
            assert_eq!(book.paste(ada, &result(101 + step, 4), now), Ok(()));
        }
        assert_eq!(book.count.0, 100 - day(NOW));
    }

    #[test]
    fn of_five_it_takes_three() {
        let who: [UserId; 5] = some();
        let mut book = book();
        for ada in who {
            book.paste(ada, &result(100, 4), NOW).unwrap();
        }
        let next = NOW + DAY;
        for (n, bo) in who.into_iter().enumerate() {
            let far = book.paste(bo, &result(5000, 1), next);
            let expected = if n < 2 {
                Err(Refused::AnotherDay)
            } else {
                Ok(())
            };
            assert_eq!(far, expected, "{n}");
        }
        // The two before paste once more; what counted under the old numbers and could
        // still change is gone.
        assert_eq!(book.paste(who[0], &result(5000, 1), next), Ok(()));
        assert_eq!(book.this_week(&who, next)[0].1, 6);
    }

    /// A slip of someone alone: the next right one puts it right.
    #[test]
    fn alone_one_slip_is_put_right_at_once() {
        let [ada] = some();
        let mut book = book();
        book.paste(ada, &result(100, 4), NOW).unwrap();
        assert_eq!(book.paste(ada, &result(5000, 4), NOW), Ok(()));
        assert_eq!(book.paste(ada, &result(100, 4), NOW), Ok(()));
        assert_eq!(book.paste(ada, &result(101, 4), NOW + DAY), Ok(()));
        assert_eq!(book.this_week(&[ada], NOW + DAY), [(1, 6, vec![ada])]);
        // An old one still isn't today's.
        let old = book.paste(ada, &result(90, 1), NOW + DAY);
        assert_eq!(old, Err(Refused::AnotherDay));
        assert_eq!(book.count.0, 100 - day(NOW));
    }

    /// Someone alone can't play a month in an evening, and at most one day ahead in all.
    #[test]
    fn alone_nobody_gets_more_than_a_day_ahead() {
        let [ada] = some();
        let mut greedy = book();
        for number in 100..130 {
            let _ = greedy.paste(ada, &result(number, 1), NOW);
        }
        assert!(greedy.this_month(&[ada], NOW)[0].1 <= 2 * 6);
        let mut book = book();
        for n in 0..6 {
            for number in [100 + n, 101 + n] {
                let _ = book.paste(ada, &result(number, 1), NOW + DAY * n);
            }
        }
        let now = NOW + DAY * 5;
        assert_eq!(book.this_month(&[ada], now), [(1, 7 * 6, vec![ada])]);
    }

    /// Late once, and right again after: the week doesn't stay a day off.
    #[test]
    fn alone_a_late_one_doesnt_move_the_day_for_good() {
        let [ada] = some();
        let mut book = book();
        book.paste(ada, &result(100, 4), NOW).unwrap();
        // Yesterday's, a day later, and then the right one.
        let _ = book.paste(ada, &result(100, 4), NOW + DAY);
        assert_eq!(book.count.0, 99 - day(NOW));
        book.paste(ada, &result(102, 4), NOW + DAY * 2).unwrap();
        assert_eq!(book.count.0, 100 - day(NOW));
    }

    /// Two who help each other get one ahead a day too, not a month in an evening.
    #[test]
    fn two_together_get_one_ahead_a_day() {
        let [ada, bo] = some();
        let mut book = book();
        for number in 100..110 {
            for who in [ada, bo] {
                let _ = book.paste(who, &result(number, 1), NOW);
            }
        }
        let first = &book.this_month(&[ada, bo], NOW)[0];
        assert!(first.1 <= 2 * 6, "{first:?}");
    }

    /// What was said out of twenty isn't a score out of six.
    #[test]
    fn when_the_tries_change_what_counted_so_goes() {
        let [ada, bo, cy] = some();
        let mut book = book();
        let mut twenty = result(100, 20);
        twenty.score.of = MOST_TRIES;
        book.paste(ada, &twenty, NOW).unwrap();
        let _ = book.paste(bo, &result(100, 4), NOW);
        assert_eq!(book.paste(cy, &result(100, 4), NOW), Ok(()));
        let shown = groups(&book.message(100, &[ada, bo, cy]));
        assert_eq!(shown, [("4/6, 3 points".to_owned(), vec![cy])]);
        assert_eq!(book.this_week(&[ada], NOW), []);
    }

    #[test]
    fn who_left_and_who_has_nothing_any_more_is_forgotten() {
        let [ada, bo, cy] = some();
        let mut book = book();
        for who in [ada, bo] {
            book.paste(who, &result(100, 4), NOW).unwrap();
        }
        let _ = book.paste(cy, &result(7000, 4), NOW);
        assert_eq!(book.people(), [ada, bo, cy]);
        book.turn(NOW + DAY * 7);
        assert_eq!(book.people(), [ada, bo], "a week without a result");
        book.keep_only(&[bo]);
        assert_eq!(book.people(), [bo]);
        // January is over, and December with it.
        book.turn(datetime!(2027-01-31 12:00 UTC));
        assert!(!book.is_empty());
        book.turn(datetime!(2027-02-01 12:00 UTC));
        assert!(book.is_empty());
    }

    #[test]
    fn a_wrong_first_number_is_put_right_by_two_others() {
        let [joker, bo, cy] = some();
        let mut book = book();
        book.paste(joker, &result(9000, 1), NOW).unwrap();
        let right = result(100, 4);
        assert_eq!(book.paste(bo, &right, NOW), Err(Refused::AnotherDay));
        assert_eq!(book.paste(cy, &right, NOW), Ok(()));
        assert_eq!(book.paste(bo, &right, NOW), Ok(()));
        let all = [joker, bo, cy];
        assert_eq!(book.this_week(&all, NOW), [(1, 3, vec![bo, cy])]);
        assert_eq!(book.card(9000, NOW), None);
    }

    #[test]
    fn another_number_of_tries_is_as_far_as_another_day() {
        let [ada, bo] = some();
        let mut book = book();
        book.paste(ada, &result(100, 4), NOW).unwrap();
        let mut easy = result(100, 1);
        easy.score.of = MOST_TRIES;
        assert_eq!(book.paste(bo, &easy, NOW), Err(Refused::AnotherDay));
    }

    #[test]
    fn nothing_counts_twice_when_the_day_moves_by_one() {
        let [ada, bo, cy] = some();
        let mut book = book();
        // Just after midnight in the east, so the numbers seem one ahead.
        book.paste(ada, &result(101, 1), NOW).unwrap();
        let next = NOW + DAY;
        for who in [bo, cy, ada] {
            book.paste(who, &result(101, 1), next).ok();
        }
        assert_eq!(book.count.0, 100 - day(NOW), "most say so");
        let later = NOW + 3 * DAY;
        book.turn(later);
        for who in [ada, bo, cy] {
            assert_eq!(
                book.paste(who, &result(101, 1), later),
                Err(Refused::TooOld)
            );
        }
        assert_eq!(book.this_week(&[ada, bo, cy], later)[0].1, 6);
    }

    #[test]
    fn a_week_and_a_month_add_up_and_ties_share_a_place() {
        let [ada, bo, cy] = some();
        let all = [ada, bo, cy];
        let mut book = book();
        // Wednesday the 23rd to Saturday the 2nd.
        for n in 0..=10u32 {
            let now = NOW + DAY * n;
            book.paste(ada, &result(100 + n, 3), now).unwrap();
            book.paste(bo, &result(100 + n, 3), now).unwrap();
            if n % 2 == 0 {
                book.paste(cy, &result(100 + n, 1), now).unwrap();
            }
        }
        let now = NOW + DAY * 10;
        // Monday to Saturday: six days of 4 points, and three of 6.
        assert_eq!(
            book.this_week(&all, now),
            [(1, 24, vec![ada, bo]), (3, 18, vec![cy])]
        );
        // Wednesday to Sunday.
        assert_eq!(book.last_week(&all, now), Some((1, 20, vec![ada, bo])));
        // January's first two days; December's nine are last month's.
        assert_eq!(
            book.this_month(&all, now),
            [(1, 8, vec![ada, bo]), (3, 6, vec![cy])]
        );
        // Without the two ahead, the third is first.
        assert_eq!(book.this_week(&[cy], now), [(1, 18, vec![cy])]);
        // Two months later nothing is left.
        book.turn(now + DAY * 60);
        assert!(
            book.rows
                .iter()
                .all(|r| r.months.is_empty() && r.weeks.is_empty())
        );
    }

    #[test]
    fn the_first_card_of_a_week_says_who_won_the_last() {
        let [ada, bo] = some();
        let mut book = book();
        book.paste(ada, &result(100, 2), NOW).unwrap();
        book.paste(bo, &result(100, 4), NOW).unwrap();
        let monday = NOW + 5 * DAY;
        book.paste(bo, &result(105, 4), monday).unwrap();
        let won = ("Won last week with 5 points".to_owned(), vec![ada]);
        assert_eq!(groups(&book.message(105, &[ada, bo])).last(), Some(&won));
        book.paste(bo, &result(106, 4), monday + DAY).unwrap();
        assert_eq!(groups(&book.message(106, &[ada, bo])).len(), 1);
    }

    #[test]
    fn a_card_is_used_for_three_hours() {
        let mut book = book();
        book.paste(UserId::new(), &result(100, 2), NOW).unwrap();
        let card = MessageId::new();
        book.set_card(100, Some(card), NOW);
        assert_eq!(book.card(100, NOW + 179 * MINUTE), Some(card));
        assert_eq!(book.card(100, NOW + 180 * MINUTE), None);
        assert_eq!(book.card(101, NOW), None);
        book.set_card(100, None, NOW);
        assert_eq!(book.card(100, NOW), None);
    }

    #[test]
    fn however_many_play_it_fits_one_stored_value_and_one_card() {
        let mut book = Book::new(ChannelId::new(), &"語".repeat(NAME_CHARS));
        let who: Vec<UserId> = (0..MOST).map(|_| UserId::new()).collect();
        let first = 9_999_900;
        for n in 0..=40u32 {
            let now = NOW + DAY * n;
            for number in [first + n - u32::from(n > 0), first + n] {
                for (i, who) in who.iter().enumerate() {
                    let tries = 1 + (i % usize::from(MOST_TRIES)) as u8;
                    for tries in [tries % MOST_TRIES + 1, tries] {
                        let mut result = result(number, tries);
                        result.score.of = MOST_TRIES;
                        // Half of them correct it.
                        if i % 2 == 0 || tries % 2 == 0 {
                            let _ = book.paste(*who, &result, now);
                        }
                    }
                }
            }
            let extra = book.paste(UserId::new(), &result(first + n, 1), now);
            assert_eq!(extra, Err(Refused::Full));
            for number in 0..3 {
                book.set_card(
                    first as i32 + n as i32 - number,
                    Some(MessageId::new()),
                    now,
                );
            }
            let kept = serde_json::to_string(&book).unwrap();
            assert!(kept.len() < 16 * 1024, "{}", kept.len());
            let shown = book.message((first + n) as i32, &who);
            let groups = groups(&shown);
            assert!(groups.len() < 32, "{}", groups.len());
            assert!(groups.iter().all(|(_, who)| who.len() <= 50));
            assert!(groups.iter().map(|(_, who)| who.len()).sum::<usize>() <= 100);
        }
    }
}
