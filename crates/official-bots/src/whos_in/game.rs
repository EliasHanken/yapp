//! One question, "Who's in for Valorant?": who said what, and what is to be said when.
//! It knows no server and no clock: it's told the time, and answers.
//!
//! The rules it keeps:
//!
//! - **What's needed isn't a limit.** Five wanted and seven in is fine. The limit is
//!   [`MAX_IN`], what one card and one message can name; whoever comes when it's full is
//!   told, and keeps the answer they had.
//! - **At most two messages**, each once, mentioning only people who are in: that it's on,
//!   and that it starts soon (or that it was cancelled after all, if that comes first).
//!   When it fills in the last half hour, those are one.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_bot::types::{ClientMessageId, UserId};

/// How many can be asked for, the asker included.
pub const NEEDED: std::ops::RangeInclusive<u32> = 2..=50;
/// How many are asked for when nobody says.
pub const NEEDED_UNSAID: u32 = 2;
/// The most people in: as many as one message mentions.
pub const MAX_IN: usize = 50;
/// The most who may say maybe: with those in and the asker, what one card holds.
pub const MAX_MAYBE: usize = 49;
/// How far ahead a game may be.
pub const AHEAD: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// When people are reminded, before it starts.
pub const REMIND_BEFORE: Duration = Duration::from_secs(10 * 60);
/// Filled this shortly before it starts, one message does for both.
const ONE_MESSAGE_WITHIN: Duration = Duration::from_secs(30 * 60);
/// How late a message may be and still be worth a notification (the bot was away).
const STILL_USEFUL: Duration = Duration::from_secs(15 * 60);
/// How long after its start the card stays open.
pub const CLOSES_AFTER: Duration = Duration::from_secs(2 * 60 * 60);

/// Someone who answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: UserId,
    /// What a mention needs.
    pub username: String,
}

/// What the buttons say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    In,
    Maybe,
    Cant,
}

/// Why an answer didn't count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It's over, or was cancelled.
    Over,
    /// As many as fit are in already.
    Full,
    /// As many as fit said maybe already.
    FullOfMaybes,
    /// Only the asker cancels it.
    NotYours,
    /// They changed their answer too often just now.
    TooOften,
}

/// What a message about a game says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Enough are in.
    On,
    /// It's about to start.
    Soon,
    /// It was on, and isn't any more.
    Cancelled,
}

/// A message about a game, noted before it's sent: sent again under the same id, it's
/// still one message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub kind: Kind,
    pub id: ClientMessageId,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// It's in the channel, or never will be.
    pub done: bool,
    /// It may be in the channel, though nobody said so: the answer to it was lost. Not
    /// kept: a bot that starts can't know.
    #[serde(skip, default = "unknown")]
    perhaps: bool,
}

fn unknown() -> bool {
    true
}

/// Where a game is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Not enough yet.
    Asking,
    /// Enough are in.
    On,
    /// Its time came, and not enough were in.
    Short,
    Over,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    pub what: String,
    /// When it starts; none is now.
    #[serde(with = "time::serde::rfc3339::option")]
    pub at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339")]
    pub asked_at: OffsetDateTime,
    /// How many it needs, the asker included.
    pub needed: u32,
    pub asker: UserId,
    /// In the order they said so.
    pub going: Vec<Person>,
    pub maybe: Vec<Person>,
    said: Vec<Said>,
    pub cancelled: bool,
}

impl Game {
    /// `asker` asks, and is in.
    pub fn new(
        what: String,
        at: Option<OffsetDateTime>,
        needed: u32,
        asker: Person,
        now: OffsetDateTime,
    ) -> Game {
        Game {
            what,
            at,
            asked_at: now,
            needed,
            asker: asker.id,
            going: vec![asker],
            maybe: Vec::new(),
            said: Vec::new(),
            cancelled: false,
        }
    }

    pub fn starts(&self) -> OffsetDateTime {
        self.at.unwrap_or(self.asked_at)
    }

    pub fn closes(&self) -> OffsetDateTime {
        self.starts() + CLOSES_AFTER
    }

    pub fn enough(&self) -> bool {
        self.going.len() >= self.needed as usize
    }

    pub fn phase(&self, now: OffsetDateTime) -> Phase {
        match () {
            () if self.cancelled => Phase::Cancelled,
            () if now >= self.closes() => Phase::Over,
            () if self.enough() => Phase::On,
            () if self.at.is_some_and(|at| now >= at) => Phase::Short,
            () => Phase::Asking,
        }
    }

    /// Whether people can still answer.
    pub fn open(&self, now: OffsetDateTime) -> bool {
        !matches!(self.phase(now), Phase::Over | Phase::Cancelled)
    }

    /// `who` pressed a button. Whether that changed anything.
    pub fn answer(
        &mut self,
        who: Person,
        answer: Answer,
        now: OffsetDateTime,
    ) -> Result<bool, Refused> {
        if !self.open(now) {
            return Err(Refused::Over);
        }
        let (list, most, full) = match answer {
            Answer::In => (&self.going, MAX_IN, Refused::Full),
            Answer::Maybe => (&self.maybe, MAX_MAYBE, Refused::FullOfMaybes),
            Answer::Cant => return Ok(self.keep(|p| p.id != who.id)),
        };
        if list.iter().any(|p| p.id == who.id) {
            return Ok(false);
        }
        if list.len() >= most {
            return Err(full);
        }
        self.keep(|p| p.id != who.id);
        match answer {
            Answer::In => self.going.push(who),
            Answer::Maybe | Answer::Cant => self.maybe.push(who),
        }
        Ok(true)
    }

    /// `who` pressed Cancel. Whether that changed anything.
    pub fn cancel(&mut self, who: UserId, now: OffsetDateTime) -> Result<bool, Refused> {
        if who != self.asker {
            return Err(Refused::NotYours);
        }
        if !self.open(now) {
            return Err(Refused::Over);
        }
        self.cancelled = true;
        Ok(true)
    }

    /// Everyone who answered.
    pub fn people(&self) -> Vec<UserId> {
        self.going.iter().chain(&self.maybe).map(|p| p.id).collect()
    }

    /// Only `there` can still see it: the others are out. Whether anyone was.
    pub fn only(&mut self, there: &[UserId]) -> bool {
        self.keep(|p| there.contains(&p.id))
    }

    fn keep(&mut self, stays: impl Fn(&Person) -> bool) -> bool {
        let before = self.going.len() + self.maybe.len();
        self.going.retain(&stays);
        self.maybe.retain(&stays);
        self.going.len() + self.maybe.len() != before
    }

    /// Whether a message of `kind` would be true, and of use, at `now`.
    fn holds(&self, kind: Kind, now: OffsetDateTime) -> bool {
        match kind {
            Kind::On => self.open(now) && self.enough(),
            Kind::Soon => self.open(now) && !self.going.is_empty() && now < self.useful_until(),
            Kind::Cancelled => self.cancelled && now < self.useful_until(),
        }
    }

    /// The message to send now, if one is due and not noted yet.
    pub fn due(&self, now: OffsetDateTime) -> Option<Kind> {
        let on = self.said.iter().find(|s| s.kind == Kind::On);
        let kind = match on {
            None => Kind::On,
            Some(_) if self.said.len() > 1 => return None,
            Some(_) if self.cancelled => Kind::Cancelled,
            Some(on) if self.reminder(on).is_some_and(|at| now >= at) => Kind::Soon,
            Some(_) => return None,
        };
        self.holds(kind, now).then_some(kind)
    }

    /// When people told it's `on` are reminded, if they are.
    fn reminder(&self, on: &Said) -> Option<OffsetDateTime> {
        let at = self.at?;
        (on.at < at - ONE_MESSAGE_WITHIN).then(|| at - REMIND_BEFORE)
    }

    /// Whether a message sent now that it's on also is the reminder.
    pub fn starts_soon(&self, now: OffsetDateTime) -> bool {
        self.at.is_none_or(|at| now >= at - ONE_MESSAGE_WITHIN)
    }

    /// Until when it's worth telling people that it starts, or doesn't.
    fn useful_until(&self) -> OffsetDateTime {
        let from = match (self.at, self.said.first()) {
            (Some(at), _) => at,
            (None, Some(on)) => on.at,
            (None, None) => self.asked_at,
        };
        from + STILL_USEFUL
    }

    /// Note that a message of `kind` is about to be sent.
    pub fn say(&mut self, kind: Kind, now: OffsetDateTime) {
        self.said.push(Said {
            kind,
            id: ClientMessageId::new(),
            at: now,
            done: false,
            perhaps: false,
        });
    }

    /// The message noted but not known to be sent, if it's still true.
    pub fn unsent(&self, now: OffsetDateTime) -> Option<&Said> {
        (self.said.last()).filter(|s| !s.done && self.holds(s.kind, now))
    }

    /// Forget the message noted last if it isn't true any more and nobody can have seen
    /// it: then nothing was said. Whether it was forgotten.
    pub fn unsay(&mut self, now: OffsetDateTime) -> bool {
        let unsaid =
            (self.said.last()).is_some_and(|s| !s.done && !s.perhaps && !self.holds(s.kind, now));
        if unsaid {
            self.said.pop();
        }
        unsaid
    }

    /// The last message noted was sent, and what became of it isn't known.
    pub fn lost(&mut self) {
        if let Some(said) = self.said.last_mut() {
            said.perhaps = true;
        }
    }

    /// The last message noted is sent, or never will be.
    pub fn sent(&mut self) {
        if let Some(said) = self.said.last_mut() {
            said.done = true;
        }
    }

    /// The next moment something happens by itself.
    pub fn next(&self, now: OffsetDateTime) -> OffsetDateTime {
        let on = self.said.iter().find(|s| s.kind == Kind::On);
        let remind = on.and_then(|on| self.reminder(on));
        [remind, self.at, Some(self.closes())]
            .into_iter()
            .flatten()
            .filter(|at| *at > now)
            .min()
            .unwrap_or(now)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use time::macros::datetime;

    use super::*;

    const ASKED: OffsetDateTime = datetime!(2026-12-22 18:00 UTC);
    const NINE: OffsetDateTime = datetime!(2026-12-22 21:00 UTC);
    const MINUTE: Duration = Duration::from_secs(60);

    fn person(name: &str) -> Person {
        Person {
            id: UserId::new(),
            username: name.into(),
        }
    }

    fn game(at: Option<OffsetDateTime>, needed: u32) -> Game {
        Game::new("Valorant".into(), at, needed, person("ada"), ASKED)
    }

    fn fill(g: &mut Game, now: OffsetDateTime) {
        while !g.enough() {
            g.answer(person("someone"), Answer::In, now).unwrap();
        }
    }

    /// Send what's due at `now`, as the bot does.
    fn tell(g: &mut Game, now: OffsetDateTime) -> Option<Kind> {
        let kind = g.due(now)?;
        g.say(kind, now);
        g.sent();
        Some(kind)
    }

    #[test]
    fn another_answer_takes_the_place_of_the_last() {
        let mut g = game(None, 5);
        let bo = person("bo");
        assert_eq!(g.answer(bo.clone(), Answer::Maybe, ASKED), Ok(true));
        assert_eq!(g.answer(bo.clone(), Answer::In, ASKED), Ok(true));
        assert_eq!(g.answer(bo.clone(), Answer::In, ASKED), Ok(false));
        assert_eq!((g.going.len(), g.maybe.len()), (2, 0));
        assert_eq!(g.answer(bo.clone(), Answer::Cant, ASKED), Ok(true));
        assert_eq!(g.answer(bo, Answer::Cant, ASKED), Ok(false));
        assert_eq!((g.going.len(), g.maybe.len()), (1, 0));
    }

    #[test]
    fn the_last_place_goes_to_one_and_the_other_keeps_their_answer() {
        let mut g = game(None, 5);
        for _ in 1..MAX_IN - 1 {
            g.answer(person("x"), Answer::In, ASKED).unwrap();
        }
        let (bo, cy) = (person("bo"), person("cy"));
        g.answer(cy.clone(), Answer::Maybe, ASKED).unwrap();
        assert_eq!(g.answer(bo, Answer::In, ASKED), Ok(true));
        assert_eq!(g.answer(cy.clone(), Answer::In, ASKED), Err(Refused::Full));
        assert_eq!(g.maybe, [cy]);
        for _ in 1..MAX_MAYBE {
            g.answer(person("y"), Answer::Maybe, ASKED).unwrap();
        }
        let r = g.answer(person("z"), Answer::Maybe, ASKED);
        assert_eq!(r, Err(Refused::FullOfMaybes));
        // What a card holds: 50 in a group, 100 in all, the asker by name too.
        assert_eq!(MAX_IN + MAX_MAYBE + 1, 100);
    }

    #[test]
    fn people_hear_that_its_on_and_ten_minutes_before_and_nothing_else() {
        let mut g = game(Some(NINE), 3);
        assert_eq!(g.due(ASKED), None);
        fill(&mut g, ASKED);
        assert_eq!(tell(&mut g, ASKED), Some(Kind::On));
        // Someone drops out and another comes: it was on already.
        let last = g.going.last().unwrap().clone();
        g.answer(last, Answer::Cant, ASKED + MINUTE).unwrap();
        assert_eq!(g.phase(ASKED + MINUTE), Phase::Asking);
        fill(&mut g, ASKED + 2 * MINUTE);
        assert_eq!(tell(&mut g, ASKED + 2 * MINUTE), None);
        assert_eq!(g.next(ASKED), NINE - REMIND_BEFORE);
        assert_eq!(tell(&mut g, NINE - 11 * MINUTE), None);
        assert_eq!(tell(&mut g, NINE - 10 * MINUTE), Some(Kind::Soon));
        for later in 0..300 {
            assert_eq!(tell(&mut g, NINE + later * MINUTE), None);
        }
    }

    #[test]
    fn filled_in_the_last_half_hour_one_message_does() {
        let mut g = game(Some(NINE), 2);
        let late = NINE - 29 * MINUTE;
        fill(&mut g, late);
        assert!(g.starts_soon(late) && !g.starts_soon(NINE - 31 * MINUTE));
        assert_eq!(tell(&mut g, late), Some(Kind::On));
        assert_eq!(tell(&mut g, NINE - 10 * MINUTE), None);
        assert_eq!(g.next(late), NINE);

        // Without a time, too.
        let mut g = game(None, 2);
        fill(&mut g, ASKED);
        assert_eq!(tell(&mut g, ASKED), Some(Kind::On));
        assert_eq!(tell(&mut g, ASKED + 11 * MINUTE), None);
    }

    #[test]
    fn a_reminder_is_late_only_while_its_worth_it() {
        let mut g = game(Some(NINE), 2);
        fill(&mut g, ASKED);
        tell(&mut g, ASKED);
        assert_eq!(g.due(NINE + 14 * MINUTE), Some(Kind::Soon));
        assert_eq!(g.due(NINE + 15 * MINUTE), None);
        // Noted before a restart, it's still the one to send, and then not any more.
        g.say(Kind::Soon, NINE - 10 * MINUTE);
        assert!(g.unsent(NINE + 14 * MINUTE).is_some());
        assert!(g.unsent(NINE + 15 * MINUTE).is_none());
        assert_eq!(g.due(NINE), None);
    }

    #[test]
    fn cancelled_after_it_was_on_people_hear_of_it_in_place_of_the_reminder() {
        let asker = |g: &Game| g.asker;
        let mut g = game(Some(NINE), 2);
        assert_eq!(g.cancel(UserId::new(), ASKED), Err(Refused::NotYours));
        fill(&mut g, ASKED);
        tell(&mut g, ASKED);
        assert_eq!(g.cancel(asker(&g), ASKED), Ok(true));
        assert_eq!(tell(&mut g, ASKED), Some(Kind::Cancelled));
        assert_eq!(tell(&mut g, NINE - 10 * MINUTE), None);
        assert_eq!(
            g.answer(person("bo"), Answer::In, ASKED),
            Err(Refused::Over)
        );

        // Nobody was told it's on: nobody needs to hear it isn't.
        let mut g = game(Some(NINE), 5);
        g.cancel(asker(&g), ASKED).unwrap();
        assert_eq!(g.due(ASKED), None);
        // Nor a third time.
        let mut g = game(Some(NINE), 2);
        fill(&mut g, ASKED);
        tell(&mut g, ASKED);
        assert_eq!(tell(&mut g, NINE - 10 * MINUTE), Some(Kind::Soon));
        g.cancel(asker(&g), NINE - 9 * MINUTE).unwrap();
        assert_eq!(g.due(NINE - 9 * MINUTE), None);
    }

    #[test]
    fn a_message_that_never_went_out_and_isnt_true_any_more_was_never_said() {
        let mut g = game(Some(NINE), 2);
        fill(&mut g, ASKED);
        g.say(Kind::On, ASKED);
        assert!(!g.unsay(ASKED), "still true");
        let bo = g.going[1].clone();
        g.answer(bo.clone(), Answer::Cant, ASKED).unwrap();
        assert!(g.unsent(ASKED).is_none(), "one short again");
        assert!(g.unsay(ASKED));
        g.answer(bo, Answer::In, ASKED).unwrap();
        assert_eq!(g.due(ASKED), Some(Kind::On));
        // Told it's on, and cancelled as the reminder was about to go: they hear that.
        tell(&mut g, ASKED);
        g.say(Kind::Soon, NINE - 10 * MINUTE);
        g.cancel(g.asker, NINE - 10 * MINUTE).unwrap();
        assert!(g.unsay(NINE - 10 * MINUTE));
        assert_eq!(g.due(NINE - 10 * MINUTE), Some(Kind::Cancelled));
        // If they may have heard it, that stands, also after a restart.
        let mut g = game(Some(NINE), 2);
        fill(&mut g, ASKED);
        g.say(Kind::On, ASKED);
        g.cancel(g.asker, ASKED).unwrap();
        let kept = serde_json::to_string(&g).unwrap();
        g.lost();
        for mut g in [g, serde_json::from_str(&kept).unwrap()] {
            assert!(!g.unsay(ASKED) && g.unsent(ASKED).is_none());
            assert_eq!(g.due(ASKED), Some(Kind::Cancelled));
        }
    }

    #[test]
    fn not_enough_by_then_it_says_so_and_closes_two_hours_later() {
        let mut g = game(Some(NINE), 5);
        assert_eq!(g.phase(NINE - MINUTE), Phase::Asking);
        assert_eq!(g.phase(NINE), Phase::Short);
        assert_eq!(g.next(ASKED), NINE);
        assert_eq!(g.next(NINE), NINE + CLOSES_AFTER);
        assert_eq!(g.phase(NINE + CLOSES_AFTER), Phase::Over);
        assert_eq!(g.next(NINE + CLOSES_AFTER), NINE + CLOSES_AFTER);
        // It can still fill until then.
        fill(&mut g, NINE + MINUTE);
        assert_eq!(tell(&mut g, NINE + MINUTE), Some(Kind::On));
        // Asked for now, it's not short after a moment.
        assert_eq!(game(None, 5).phase(ASKED + 90 * MINUTE), Phase::Asking);
    }

    #[test]
    fn whoever_is_gone_no_longer_counts() {
        let mut g = game(Some(NINE), 2);
        let bo = person("bo");
        g.answer(bo.clone(), Answer::In, ASKED).unwrap();
        assert!(!g.only(&g.people()));
        assert!(g.only(&[g.asker]));
        assert!(!g.enough());
        assert_eq!(g.due(ASKED), None, "one short again");
        assert!(g.going.iter().all(|p| p.id != bo.id));
    }
}
