//! Which daily games each channel of a workspace has, and where each one's results are
//! kept: a bot can't list its keys.

use serde::{Deserialize, Serialize};
use time::Date;
use yapp_bot::types::ChannelId;

use super::super::scores::When;

/// Where the list is kept.
pub const SHELF: &str = "daily";
/// Games in one channel, and in a workspace: what fits the bot's storage beside the rest.
const HERE: usize = 8;
const ALL: usize = 60;
/// A game nobody played this long, in days, makes room for another when there's none.
const LEFT: i32 = 14;

/// A game in a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub channel: ChannelId,
    pub name: String,
    place: usize,
    /// The day someone last played it, in days since long ago.
    last: i32,
}

impl Entry {
    /// Where its results are kept. A place may have been another game's before.
    pub fn key(&self) -> String {
        format!("daily:{}", self.place)
    }

    fn is(&self, channel: ChannelId, name: &str) -> bool {
        self.channel == channel && self.name.to_lowercase() == name.to_lowercase()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shelf(Vec<Entry>);

impl Shelf {
    /// Someone plays `name` in `channel` on `today`; none if there's no room for it.
    pub fn take(&mut self, channel: ChannelId, name: &str, today: Date) -> Option<Entry> {
        let day = today.to_julian_day();
        if let Some(entry) = self.0.iter_mut().find(|e| e.is(channel, name)) {
            entry.last = day;
            return Some(entry.clone());
        }
        // Like every score, none older than last month.
        let since = When::on(today).before();
        (self.0).retain(|e| Date::from_julian_day(e.last).is_ok_and(|d| When::on(d) >= since));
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
            place: (0..ALL).find(free)?,
            last: day,
        };
        self.0.push(entry.clone());
        Some(entry)
    }

    /// Take away the game among `those` that nobody played for the longest.
    fn make_room(&mut self, day: i32, those: impl Fn(&Entry) -> bool) -> Option<()> {
        let among = self.0.iter().enumerate().filter(|(_, e)| those(e));
        let (at, oldest) = among.min_by_key(|(_, e)| e.last)?;
        if day - oldest.last < LEFT {
            return None;
        }
        self.0.remove(at);
        Some(())
    }

    /// The games of `channel`, the one played last first.
    pub fn here(&self, channel: ChannelId) -> Vec<&Entry> {
        let mut here: Vec<&Entry> = self.0.iter().filter(|e| e.channel == channel).collect();
        here.sort_by_key(|e| std::cmp::Reverse(e.last));
        here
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use time::macros::date;

    use super::super::paste::NAME_CHARS;
    use super::*;

    const TODAY: Date = date!(2026 - 12 - 23);

    #[test]
    fn a_game_is_the_same_however_its_name_is_written_but_only_in_its_channel() {
        let (one, two) = (ChannelId::new(), ChannelId::new());
        let mut shelf = Shelf::default();
        let first = shelf.take(one, "Somegame", TODAY).unwrap();
        assert_eq!(shelf.take(one, "SOMEGAME", TODAY), Some(first.clone()));
        let other = shelf.take(two, "Somegame", TODAY).unwrap();
        assert_ne!(first.key(), other.key());
        assert_eq!(shelf.here(one), [&first]);
    }

    #[test]
    fn made_up_games_dont_keep_others_out_for_good() {
        let here = ChannelId::new();
        let mut shelf = Shelf::default();
        for n in 0..HERE {
            assert!(shelf.take(here, &format!("g{n}"), TODAY).is_some());
        }
        assert_eq!(shelf.take(here, "more", TODAY), None);
        assert!(shelf.take(ChannelId::new(), "more", TODAY).is_some());
        let later = date!(2027 - 01 - 06);
        shelf.take(here, "g0", later);
        assert!(shelf.take(here, "more", later).is_some());
        let names: Vec<&str> = shelf.here(here).iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"g0") && !names.contains(&"g1"), "{names:?}");
    }

    #[test]
    fn what_nobody_played_since_last_month_is_forgotten() {
        let here = ChannelId::new();
        let mut shelf = Shelf::default();
        let old = shelf.take(here, "old", TODAY).unwrap();
        let before = shelf.clone();
        shelf.take(ChannelId::new(), "new", date!(2027 - 01 - 31));
        assert_eq!(shelf.here(here).len(), 1);
        assert!(shelf.left_since(&before).is_empty());
        let before = shelf.clone();
        shelf.take(ChannelId::new(), "newer", date!(2027 - 02 - 01));
        assert!(shelf.here(here).is_empty());
        assert!(
            before.left_since(&shelf).is_empty(),
            "nothing the other way"
        );
        // Its place went to the new one, whose results take the old ones' place.
        let newer = shelf.0.last().unwrap();
        assert_eq!(newer.key(), old.key());
    }

    #[test]
    fn a_full_shelf_fits_one_stored_value() {
        let mut shelf = Shelf::default();
        let mut taken = 0;
        for n in 0..ALL + 5 {
            let name = format!("{}{n:02}", "語".repeat(NAME_CHARS - 2));
            taken += usize::from(shelf.take(ChannelId::new(), &name, TODAY).is_some());
        }
        assert_eq!(taken, ALL);
        let kept = serde_json::to_string(&shelf).unwrap();
        assert!(kept.len() < 16 * 1024, "{}", kept.len());
    }
}
