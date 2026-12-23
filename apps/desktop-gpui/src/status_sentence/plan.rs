//! What setting a status will do, worked out as it's typed so it can be said first: the
//! text people will see, and when it goes.

use time::OffsetDateTime;
use yapp_protocol::profile::StatusTextDto;

use super::reading::{Goes, Reading, read};
use super::{StatusEnd, split_icon, until};
use crate::local_time;

/// What a status will say, and when it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Its text, without an end that was read from it.
    pub text: String,
    pub clear_at: Option<OffsetDateTime>,
    /// Its end was read from its words.
    pub read: bool,
}

/// The end picked for a status, while its words don't say a newer one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    end: Option<StatusEnd>,
    /// What the words said when they were last looked at.
    heard: Option<Goes>,
}

impl Picked {
    /// `end` as it was picked, for words that say `heard`.
    pub fn new(end: Option<StatusEnd>, heard: Option<Goes>) -> Self {
        Picked { end, heard }
    }

    pub fn end(self) -> Option<StatusEnd> {
        self.end
    }

    pub fn pick(&mut self, end: StatusEnd) {
        self.end = Some(end);
    }

    /// The words changed, and say `heard`: an end just written counts, not the one picked
    /// before it.
    pub fn typed(&mut self, heard: Option<Goes>) {
        if heard.is_some() && heard != self.heard {
            self.end = None;
        }
        self.heard = heard;
    }
}

/// The end marked among the choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marked {
    Choice(StatusEnd),
    /// Another one, as it reads: "17:00".
    Clock(String),
}

/// The end `typed` says at `now`. Words that were already set with no end read from them
/// (by an older version, or because you chose so) say none until you change them.
pub fn heard(typed: &str, saved: Option<&StatusTextDto>, now: OffsetDateTime) -> Option<Reading> {
    let words = |text| split_icon(text).1;
    let as_saved = saved.is_some_and(|saved| words(&saved.text) == words(typed));
    read(typed, local_time::wall_clock(now))
        .filter(|reading| !as_saved && reading.goes.moment(now).is_some())
}

/// What setting `typed` at `now` does, with the end `picked`, if one was. Without one it
/// goes when its words say, or else when the one `saved` would have: new words don't drop
/// the end you set.
pub fn plan(
    typed: &str,
    picked: Option<StatusEnd>,
    saved: Option<&StatusTextDto>,
    now: OffsetDateTime,
) -> Plan {
    let typed_text = typed.trim().to_owned();
    match (picked, heard(typed, saved, now)) {
        // With no end, "until 17:00" is only words: they stay.
        (Some(StatusEnd::Never), _) => Plan {
            text: typed_text,
            clear_at: None,
            read: false,
        },
        (Some(end), heard) => Plan {
            text: heard.map_or(typed_text, |reading| reading.text),
            clear_at: end.at(now),
            read: false,
        },
        (None, Some(reading)) => Plan {
            clear_at: reading.goes.moment(now),
            text: reading.text,
            read: true,
        },
        (None, None) => Plan {
            text: typed_text,
            clear_at: saved.and_then(|s| s.clear_at).filter(|at| *at > now),
            read: false,
        },
    }
}

impl Plan {
    /// The end marked among the choices, `picked` or not.
    pub fn marked(&self, picked: Option<StatusEnd>, now: OffsetDateTime) -> Marked {
        match (picked, self.clear_at) {
            (Some(end), _) => Marked::Choice(end),
            (None, None) => Marked::Choice(StatusEnd::Never),
            (None, at) if !self.read && at == StatusEnd::EndOfToday.at(now) => {
                Marked::Choice(StatusEnd::EndOfToday)
            }
            (None, Some(at)) => Marked::Clock(until::end(at, now)),
        }
    }

    /// When it goes, in words, and how to say so in the status itself while it doesn't.
    pub fn says(&self, now: OffsetDateTime) -> String {
        match self.clear_at {
            Some(at) if self.read => format!("{}, read from your words.", until::goes(at, now)),
            Some(at) => format!("{}.", until::goes(at, now)),
            None if read(&self.text, local_time::wall_clock(now)).is_some() => {
                "Stays until you clear it, with your words as they are.".to_owned()
            }
            None => "Write “until 17:00” and it goes by itself.".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;

    fn saved(text: &str, clear_at: Option<OffsetDateTime>) -> StatusTextDto {
        StatusTextDto {
            text: text.into(),
            clear_at,
        }
    }

    #[test]
    fn an_end_in_the_words_is_taken_out_and_kept_as_one() {
        let now = OffsetDateTime::now_utc();
        let plan = plan("🎨 Painting for 30 min", None, None, now);
        assert_eq!(plan.text, "🎨 Painting");
        assert_eq!(plan.clear_at, Some(now + Duration::minutes(30)));
        assert!(plan.read);
        assert!(plan.says(now).starts_with("Goes "));
        assert!(plan.says(now).ends_with(", read from your words."));
        assert!(matches!(plan.marked(None, now), Marked::Clock(_)));
    }

    #[test]
    fn choosing_no_end_leaves_the_words_whole() {
        let now = OffsetDateTime::now_utc();
        let never = Some(StatusEnd::Never);
        let plan = plan("Counting till 10", never, None, now);
        assert_eq!(
            (plan.text.as_str(), plan.clear_at),
            ("Counting till 10", None)
        );
        assert!(plan.says(now).starts_with("Stays until you clear it"));
        assert_eq!(plan.marked(never, now), Marked::Choice(StatusEnd::Never));
    }

    #[test]
    fn another_end_chosen_takes_the_words_place() {
        let now = OffsetDateTime::now_utc();
        let plan = plan("Lunch for 2 hours", Some(StatusEnd::InAnHour), None, now);
        assert_eq!(plan.text, "Lunch");
        assert_eq!(plan.clear_at, Some(now + Duration::hours(1)));
        assert!(!plan.read);
    }

    #[test]
    fn of_an_end_picked_and_one_written_the_newer_counts() {
        let at = |minutes| Some(Goes::After(Duration::minutes(minutes)));
        let mut picked = Picked::default();
        picked.pick(StatusEnd::InAnHour);
        picked.typed(None);
        assert_eq!(picked.end(), Some(StatusEnd::InAnHour), "only words");
        picked.typed(at(30));
        assert_eq!(picked.end(), None);
        picked.pick(StatusEnd::Never);
        picked.typed(at(30));
        assert_eq!(
            picked.end(),
            Some(StatusEnd::Never),
            "words before it changed"
        );
        picked.typed(at(20));
        assert_eq!(picked.end(), None);
    }

    #[test]
    fn a_status_from_before_keeps_its_words_and_end() {
        let now = OffsetDateTime::now_utc();
        let old = saved("Back until midnight", None);
        for typed in ["Back until midnight", "🌙 Back until midnight"] {
            let plan = plan(typed, None, Some(&old), now);
            assert_eq!((plan.text.as_str(), plan.clear_at), (typed, None));
        }
        let changed = plan("Home until midnight", None, Some(&old), now);
        assert_eq!(changed.text, "Home");
        assert!(changed.read);
    }

    #[test]
    fn new_words_keep_the_end_while_its_ahead() {
        let now = OffsetDateTime::now_utc();
        let at = now + Duration::minutes(20);
        let old = saved("Lunch", Some(at));
        assert_eq!(plan("Coffee", None, Some(&old), now).clear_at, Some(at));
        assert_eq!(plan("Coffee", None, Some(&old), at).clear_at, None);
        let never = plan("Coffee", Some(StatusEnd::Never), Some(&old), now);
        assert_eq!(never.clear_at, None);
    }

    #[test]
    fn the_end_of_today_is_marked_as_the_choice_it_was() {
        let now = OffsetDateTime::now_utc();
        let tonight = StatusEnd::EndOfToday.at(now);
        let plan = plan("Done", None, Some(&saved("Done", tonight)), now);
        assert_eq!(
            plan.marked(None, now),
            Marked::Choice(StatusEnd::EndOfToday)
        );
        assert_eq!(plan.says(now), "Goes at midnight.");
    }

    #[test]
    fn without_an_end_it_says_how_to_write_one() {
        let now = OffsetDateTime::now_utc();
        let plan = plan("Lunch", None, None, now);
        assert_eq!(plan.says(now), "Write “until 17:00” and it goes by itself.");
        assert_eq!(plan.marked(None, now), Marked::Choice(StatusEnd::Never));
    }
}
