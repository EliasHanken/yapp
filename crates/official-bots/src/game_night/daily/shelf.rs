//! Which daily games each channel of a workspace has, and where each one's results are
//! kept: a bot can't list its keys. And which ones a moderator took away.

use serde::{Deserialize, Serialize};
use time::Date;
use yapp_bot::types::{ChannelId, UserId};

use super::super::scores::When;

/// Where the list is kept.
pub const SHELF: &str = "daily";
/// Games in one channel, and in a workspace: what fits the bot's storage beside the rest.
const HERE: usize = 8;
const ALL: usize = 48;
/// Of those, how many one person may have started: nobody fills them alone.
const STARTED_HERE: usize = 4;
const STARTED: usize = 12;
/// When there's no room, a game nobody played for so many days makes some: one that only
/// its first person ever played, or one that several did.
const LEFT_ALONE: i32 = 3;
const LEFT_BY_ALL: i32 = 31;

/// Where the games that were taken away are kept.
pub const REMOVED: &str = "daily:removed";
/// How long one that was taken away stays away, in days.
const AWAY: i32 = 31;

/// A game in a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub channel: ChannelId,
    pub name: String,
    place: usize,
    /// The day someone last played it, in days since long ago.
    last: i32,
    /// Who played it first, while they're in the channel.
    by: Option<UserId>,
    /// Someone else did too.
    shared: bool,
}

/// Why a game can't start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoRoom {
    /// This person started as many as one may.
    ForYou,
    ForMore,
}

impl Entry {
    /// Where its results are kept. A place may have been another game's before.
    pub fn key(&self) -> String {
        format!("daily:{}", self.place)
    }

    /// Who played it first.
    pub fn starter(&self) -> Option<UserId> {
        self.by
    }

    fn is(&self, channel: ChannelId, name: &str) -> bool {
        self.channel == channel && self.name.to_lowercase() == name.to_lowercase()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shelf(Vec<Entry>);

impl Shelf {
    /// `who` plays `name` in `channel` on `today`. Games of theirs that were taken away
    /// count as started.
    pub fn take(
        &mut self,
        channel: ChannelId,
        name: &str,
        who: UserId,
        today: Date,
        removed: &Removed,
    ) -> Result<Entry, NoRoom> {
        let day = today.to_julian_day();
        if let Some(entry) = self.0.iter_mut().find(|e| e.is(channel, name)) {
            entry.last = day;
            entry.shared |= entry.by != Some(who);
            return Ok(entry.clone());
        }
        // Like every score, none older than last month.
        let since = When::on(today).before();
        (self.0).retain(|e| Date::from_julian_day(e.last).is_ok_and(|d| When::on(d) >= since));
        let own = self.0.iter().filter(|e| e.by == Some(who));
        let away = removed
            .0
            .iter()
            .filter(|r| r.by == Some(who) && r.is_away(today));
        let started: Vec<ChannelId> = (own.map(|e| e.channel))
            .chain(away.map(|r| r.channel))
            .collect();
        let started_here = started.iter().filter(|c| **c == channel).count();
        if started_here >= STARTED_HERE || started.len() >= STARTED {
            return Err(NoRoom::ForYou);
        }
        if self.here(channel).len() >= HERE {
            self.make_room(day, |e| e.channel == channel)?;
        }
        if self.0.len() >= ALL {
            self.make_room(day, |_| true)?;
        }
        let free = |place: &usize| self.0.iter().all(|e| e.place != *place);
        let entry = Entry {
            channel,
            name: name.to_owned(),
            place: (0..ALL).find(free).ok_or(NoRoom::ForMore)?,
            last: day,
            by: Some(who),
            shared: false,
        };
        self.0.push(entry.clone());
        Ok(entry)
    }

    /// Take away a game among `those` that was left: first those only one person played,
    /// and the one left the longest.
    fn make_room(&mut self, day: i32, those: impl Fn(&Entry) -> bool) -> Result<(), NoRoom> {
        let is_left = |e: &Entry| {
            let after = if e.shared { LEFT_BY_ALL } else { LEFT_ALONE };
            day - e.last >= after
        };
        let among = self.0.iter().enumerate();
        let left = among.filter(|(_, e)| those(e) && is_left(e));
        let first = left.min_by_key(|(_, e)| (e.shared, e.last));
        let (at, _) = first.ok_or(NoRoom::ForMore)?;
        self.0.remove(at);
        Ok(())
    }

    /// The games of `channel`, the one played last first.
    pub fn here(&self, channel: ChannelId) -> Vec<&Entry> {
        let mut here: Vec<&Entry> = self.0.iter().filter(|e| e.channel == channel).collect();
        here.sort_by_key(|e| std::cmp::Reverse(e.last));
        here
    }

    pub fn all(&self) -> &[Entry] {
        &self.0
    }

    pub fn find(&self, channel: ChannelId, name: &str) -> Option<&Entry> {
        self.0.iter().find(|e| e.is(channel, name))
    }

    /// The game kept under `key`.
    pub fn at(&self, key: &str) -> Option<&Entry> {
        self.0.iter().find(|e| e.key() == key)
    }

    pub fn remove(&mut self, game: &Entry) {
        self.0.retain(|e| e.place != game.place);
    }

    /// Who first played `game` left the channel.
    pub fn starter_left(&mut self, game: &Entry) {
        let same = self.0.iter_mut().filter(|e| e.place == game.place);
        same.for_each(|e| e.by = None);
    }

    /// The keys that were used in `before` and aren't any more.
    pub fn left_since(&self, before: &Shelf) -> Vec<String> {
        let keys = |shelf: &Shelf| -> Vec<String> { shelf.0.iter().map(Entry::key).collect() };
        let used = keys(self);
        let mut left = keys(before);
        left.retain(|key| !used.contains(key));
        left
    }
}

/// A game a moderator took away, by deleting its card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Removal {
    channel: ChannelId,
    name: String,
    by: Option<UserId>,
    on: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed(Vec<Removal>);

impl Removed {
    pub fn add(&mut self, game: &Entry, today: Date) {
        self.turn(today);
        self.0.push(Removal {
            channel: game.channel,
            name: game.name.to_lowercase(),
            by: game.by,
            on: today.to_julian_day(),
        });
        // The oldest go if there are more than fit.
        let more = self.0.len().saturating_sub(ALL);
        self.0.drain(..more);
    }

    /// Whether `name` stays away from `channel` on `today`.
    pub fn has(&self, channel: ChannelId, name: &str, today: Date) -> bool {
        let name = name.to_lowercase();
        let mut away = self.0.iter().filter(|r| r.is_away(today));
        away.any(|r| r.channel == channel && r.name == name)
    }

    /// Forget those that may come back.
    pub fn turn(&mut self, today: Date) {
        self.0.retain(|r| r.is_away(today));
    }
}

impl Removal {
    fn is_away(&self, today: Date) -> bool {
        today.to_julian_day() - self.on < AWAY
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use time::macros::date;

    use super::super::paste::NAME_CHARS;
    use super::*;

    const TODAY: Date = date!(2026 - 12 - 23);

    impl Shelf {
        /// [`Shelf::take`], with nothing taken away.
        fn play(
            &mut self,
            channel: ChannelId,
            name: &str,
            who: UserId,
            today: Date,
        ) -> Result<Entry, NoRoom> {
            self.take(channel, name, who, today, &Removed::default())
        }
    }

    #[test]
    fn a_game_is_the_same_however_its_name_is_written_but_only_in_its_channel() {
        let (one, two, ada) = (ChannelId::new(), ChannelId::new(), UserId::new());
        let mut shelf = Shelf::default();
        let first = shelf.play(one, "Somegame", ada, TODAY).unwrap();
        assert_eq!(shelf.play(one, "SOMEGAME", ada, TODAY), Ok(first.clone()));
        let other = shelf.play(two, "Somegame", ada, TODAY).unwrap();
        assert_ne!(first.key(), other.key());
        assert_eq!(shelf.here(one), [&first]);
    }

    /// Someone makes up games day after day: the ones people play stay, and there's always
    /// room for another.
    #[test]
    fn one_person_making_up_games_pushes_nobody_elses_out() {
        let (here, joker) = (ChannelId::new(), UserId::new());
        let mut shelf = Shelf::default();
        for name in ["one", "two"] {
            for _ in 0..2 {
                shelf.play(here, name, UserId::new(), TODAY).unwrap();
            }
        }
        for day in 0..30 {
            let today = TODAY + time::Duration::days(day);
            for n in 0..10 {
                let _ = shelf.play(here, &format!("g{day}-{n}"), joker, today);
            }
            let names: Vec<&str> = shelf.here(here).iter().map(|e| e.name.as_str()).collect();
            assert!(names.contains(&"one") && names.contains(&"two"), "{day}");
            assert_eq!(names.len(), 2 + STARTED_HERE, "{day}");
        }
        let today = TODAY + time::Duration::days(30);
        assert!(shelf.play(here, "real", UserId::new(), today).is_ok());
    }

    #[test]
    fn one_person_starts_only_so_many_in_a_workspace() {
        let joker = UserId::new();
        let mut shelf = Shelf::default();
        let mut start = |who| shelf.play(ChannelId::new(), "Somegame", who, TODAY);
        for _ in 0..STARTED {
            assert!(start(joker).is_ok());
        }
        assert_eq!(start(joker), Err(NoRoom::ForYou));
        assert!(start(UserId::new()).is_ok());
    }

    /// Several people fill a channel: games only one person played make room, the one left
    /// the longest first, and not before they're left.
    #[test]
    fn a_game_only_one_person_played_makes_room_first() {
        let here = ChannelId::new();
        let mut shelf = Shelf::default();
        for n in 0..HERE {
            let name = format!("g{n}");
            shelf.play(here, &name, UserId::new(), TODAY).unwrap();
            // The first ones are played by two, and the longest ago.
            let day = TODAY + time::Duration::days(i64::from(n >= 2));
            if n != 3 {
                let who = if n < 2 {
                    UserId::new()
                } else {
                    shelf.0[n].by.unwrap()
                };
                shelf.play(here, &name, who, day).unwrap();
            }
        }
        let mut more = |day| {
            let today = TODAY + time::Duration::days(day);
            let taken = shelf.play(here, &format!("more{day}"), UserId::new(), today);
            let left: Vec<String> = shelf.here(here).iter().map(|e| e.name.clone()).collect();
            (taken.is_ok(), left)
        };
        assert!(!more(2).0, "all were just played");
        let (taken, left) = more(3);
        assert!(taken && !left.contains(&"g3".into()), "{left:?}");
        for day in 4..30 {
            let (_, left) = more(day);
            assert!(left.contains(&"g0".into()) && left.contains(&"g1".into()));
        }
    }

    /// Played by several, but not for a month: nobody plays it any more.
    #[test]
    fn a_game_nobody_plays_any_more_makes_room_too() {
        let here = ChannelId::new();
        let mut shelf = Shelf::default();
        for n in 0..HERE {
            for _ in 0..2 {
                let name = format!("g{n}");
                shelf.play(here, &name, UserId::new(), TODAY).unwrap();
            }
        }
        let mut more = |day| {
            let today = TODAY + time::Duration::days(day);
            shelf.play(here, "more", UserId::new(), today).map(|_| ())
        };
        assert_eq!(more(30), Err(NoRoom::ForMore));
        assert_eq!(more(31), Ok(()));
    }

    #[test]
    fn what_nobody_played_since_last_month_is_forgotten() {
        let (here, ada) = (ChannelId::new(), UserId::new());
        let mut shelf = Shelf::default();
        let old = shelf.play(here, "old", ada, TODAY).unwrap();
        let before = shelf.clone();
        let january = date!(2027 - 01 - 31);
        shelf.play(ChannelId::new(), "new", ada, january).unwrap();
        assert_eq!(shelf.here(here).len(), 1);
        assert!(shelf.left_since(&before).is_empty());
        let february = date!(2027 - 02 - 01);
        let newer = shelf.play(ChannelId::new(), "newer", ada, february);
        assert!(shelf.here(here).is_empty());
        // Its place went to the new one, whose results take the old ones' place.
        assert_eq!(newer.unwrap().key(), old.key());
    }

    #[test]
    fn a_game_taken_away_stays_away_for_a_month_and_counts_as_started() {
        let (here, joker) = (ChannelId::new(), UserId::new());
        let (mut shelf, mut removed) = (Shelf::default(), Removed::default());
        for n in 0..STARTED_HERE {
            let game = shelf.take(here, &format!("Rude{n}"), joker, TODAY, &removed);
            let game = game.unwrap();
            shelf.remove(&game);
            removed.add(&game, TODAY);
        }
        assert!(removed.has(here, "RUDE0", TODAY) && !removed.has(here, "other", TODAY));
        assert!(!removed.has(ChannelId::new(), "Rude0", TODAY));
        let more = shelf.take(here, "Rude9", joker, TODAY, &removed);
        assert_eq!(more, Err(NoRoom::ForYou));
        let later = TODAY + time::Duration::days(i64::from(AWAY));
        assert!(!removed.has(here, "Rude0", later));
        assert!(shelf.take(here, "Rude9", joker, later, &removed).is_ok());
        removed.turn(later);
        assert_eq!(removed, Removed::default());
    }

    #[test]
    fn a_full_shelf_fits_one_stored_value() {
        let mut shelf = Shelf::default();
        let mut taken = 0;
        for n in 0..ALL + 5 {
            // The largest letters there are, of four bytes.
            let name = format!("{}{n:02}", "𠀀".repeat(NAME_CHARS - 2));
            let new = shelf.play(ChannelId::new(), &name, UserId::new(), TODAY);
            taken += usize::from(new.is_ok());
        }
        assert_eq!(taken, ALL);
        let mut removed = Removed::default();
        for game in shelf.all().iter().chain(shelf.all()) {
            removed.add(game, TODAY);
        }
        for kept in [
            serde_json::to_string(&shelf).unwrap(),
            serde_json::to_string(&removed).unwrap(),
        ] {
            assert!(kept.len() < 16 * 1024, "{}", kept.len());
        }
    }
}
