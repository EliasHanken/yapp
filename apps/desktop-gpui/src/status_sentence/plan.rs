//! What setting a status will do, worked out as it's typed so it can be said first: the
//! text people will see, and when it goes. When it goes is settled as its words change or
//! an end is picked: what was said is what's set, however long the field stays open.

use time::OffsetDateTime;
use yapp_protocol::profile::StatusTextDto;

use super::reading::{Reading, Said, read};
use super::{StatusEnd, split_icon, until};

/// What a status will say, and when it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Its text, without an end that was read from it.
    pub text: String,
    pub clear_at: Option<OffsetDateTime>,
    pub from: EndFrom,
}

/// Where a status being written has its end from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EndFrom {
    /// The status you had: new words don't drop the end you set.
    #[default]
    Kept,
    /// Its words.
    Words,
    /// One of the choices.
    Picked(StatusEnd),
}

/// When a status being written goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ending {
    from: EndFrom,
    /// The moment it goes, by its words or the choice.
    at: Option<OffsetDateTime>,
    /// The words when they were last looked at, and the end they said.
    words: String,
    said: Option<Said>,
}

impl Ending {
    /// Look at what's `typed`, at `now`: an end just written counts, not the one picked
    /// before it. The same words mean the same moment as when they were written.
    pub fn follow(&mut self, typed: &str, saved: Option<&StatusTextDto>, now: OffsetDateTime) {
        let words = split_icon(typed).1;
        let said = heard(typed, saved).map(|reading| reading.said);
        let another = said != self.said;
        if words == self.words && !another {
            return;
        }
        (self.words, self.said) = (words.to_owned(), said);
        if matches!(self.from, EndFrom::Picked(_)) && !(another && said.is_some()) {
            return;
        }
        self.at = said.and_then(|said| said.moment(now));
        self.from = match self.at {
            Some(_) => EndFrom::Words,
            None => EndFrom::Kept,
        };
    }

    /// Go at `end`, counted from `now`, not as the words say. With no end they're only
    /// words, and stay; otherwise what to write in place of what's `typed`, if it said one.
    pub fn pick(
        &mut self,
        end: StatusEnd,
        typed: &str,
        saved: Option<&StatusTextDto>,
        now: OffsetDateTime,
    ) -> Option<String> {
        (self.from, self.at) = (EndFrom::Picked(end), end.at(now));
        without_end(typed, saved).filter(|_| end != StatusEnd::Never)
    }

    /// As if what was written or picked had meant `at`.
    #[cfg(test)]
    pub fn pretend_at(&mut self, at: OffsetDateTime) {
        self.at = Some(at);
    }

    /// Whether it's as it was before you wrote or picked one.
    pub fn is_kept(&self) -> bool {
        self.from == EndFrom::Kept
    }
}

/// The end marked among the choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marked {
    Choice(StatusEnd),
    /// Another one, as it reads: "17:00".
    Clock(String),
}

/// The end `typed` says. Words that were already set with no end read from them (by an
/// older version, or because you chose so) say none until you change them.
fn heard(typed: &str, saved: Option<&StatusTextDto>) -> Option<Reading> {
    let words = |text| split_icon(text).1;
    let as_saved = saved.is_some_and(|saved| words(&saved.text) == words(typed));
    read(typed).filter(|_| !as_saved)
}

/// What's `typed` without the end it says; `None` if it says none.
pub fn without_end(typed: &str, saved: Option<&StatusTextDto>) -> Option<String> {
    heard(typed, saved).map(|reading| reading.text)
}

/// What setting `typed` does, going at `ending`.
pub fn plan(typed: &str, ending: &Ending, saved: Option<&StatusTextDto>) -> Plan {
    let whole = || typed.trim().to_owned();
    let (text, clear_at) = match ending.from {
        EndFrom::Kept => (whole(), saved.and_then(|s| s.clear_at)),
        // "until 17:00" is only words here: they stay.
        EndFrom::Picked(StatusEnd::Never) => (whole(), None),
        EndFrom::Words | EndFrom::Picked(_) => {
            let text = without_end(typed, saved).unwrap_or_else(whole);
            (text, ending.at)
        }
    };
    Plan {
        text,
        clear_at,
        from: ending.from,
    }
}

impl Plan {
    /// Whether its end has passed: it can't be set like this.
    pub fn has_ended(&self, now: OffsetDateTime) -> bool {
        self.clear_at.is_some_and(|at| at <= now)
    }

    /// The end marked among the choices.
    pub fn marked(&self, now: OffsetDateTime) -> Marked {
        match (self.from, self.clear_at) {
            (EndFrom::Picked(end), _) => Marked::Choice(end),
            (_, None) => Marked::Choice(StatusEnd::Never),
            (EndFrom::Kept, at) if at == StatusEnd::EndOfToday.at(now) => {
                Marked::Choice(StatusEnd::EndOfToday)
            }
            (_, Some(at)) => Marked::Clock(until::end(at, now)),
        }
    }

    /// When it goes, in words, and how to say so in the status itself while it doesn't.
    pub fn says(&self, now: OffsetDateTime) -> String {
        let Some(at) = self.clear_at else {
            return match read(&self.text) {
                Some(_) => "Stays until you clear it, with your words as they are.".to_owned(),
                None => "Write “until 17:00” and it goes by itself.".to_owned(),
            };
        };
        let when = until::when(at, now);
        match self.from {
            EndFrom::Kept if self.has_ended(now) => {
                format!("It ended {when}. Choose or write a new end.")
            }
            _ if self.has_ended(now) => {
                format!("Its end passed {when}. Choose or write a new one.")
            }
            EndFrom::Words => format!("Goes {when}, read from your words."),
            _ => format!("Goes {when}."),
        }
    }

    /// When what it [says](Self::says) next changes: its end passes, or "tomorrow" is today.
    pub fn says_until(&self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        let at = self.clear_at.filter(|_| !self.has_ended(now))?;
        Some(
            StatusEnd::EndOfToday
                .at(now)
                .map_or(at, |tonight| at.min(tonight)),
        )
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

    /// `typed` at `now` over the status you had.
    fn typed(typed: &str, saved: Option<&StatusTextDto>, now: OffsetDateTime) -> (Ending, Plan) {
        let mut ending = Ending::default();
        ending.follow(typed, saved, now);
        let plan = plan(typed, &ending, saved);
        (ending, plan)
    }

    /// The same, then `end` picked.
    fn picked(typed: &str, end: StatusEnd, now: OffsetDateTime) -> (Option<String>, Plan) {
        let mut ending = Ending::default();
        ending.follow(typed, None, now);
        let instead = ending.pick(end, typed, None, now);
        let text = instead.as_deref().unwrap_or(typed);
        ending.follow(text, None, now);
        let plan = plan(text, &ending, None);
        (instead, plan)
    }

    #[test]
    fn an_end_in_the_words_is_taken_out_and_kept_as_one() {
        let now = OffsetDateTime::now_utc();
        let (_, plan) = typed("🎨 Painting for 30 min", None, now);
        assert_eq!(plan.text, "🎨 Painting");
        assert_eq!(plan.clear_at, Some(now + Duration::minutes(30)));
        assert_eq!(plan.from, EndFrom::Words);
        assert!(plan.says(now).starts_with("Goes "));
        assert!(plan.says(now).ends_with(", read from your words."));
        assert!(matches!(plan.marked(now), Marked::Clock(_)));
    }

    #[test]
    fn an_end_is_the_moment_it_was_when_it_was_written() {
        let now = OffsetDateTime::now_utc();
        let later = now + Duration::minutes(40);
        for words in ["Painting until midnight", "Painting for 30 min"] {
            let (mut ending, before) = typed(words, None, now);
            ending.follow(words, None, later);
            ending.follow(&format!("🎨 {words}"), None, later);
            let after = plan(words, &ending, None);
            assert_eq!(after, before, "{words:?}: nothing was written since");
        }
        let (mut ending, plan) = typed("Painting for 30 min", None, now);
        assert!(!plan.has_ended(now) && plan.has_ended(later));
        assert!(plan.says(later).starts_with("Its end passed "));
        assert_eq!(plan.says_until(later), None);
        ending.follow("Painting for 20 min", None, later);
        let again = super::plan("Painting for 20 min", &ending, None);
        assert_eq!(again.clear_at, Some(later + Duration::minutes(20)));
    }

    #[test]
    fn an_end_picked_counts_from_when_it_was_picked() {
        let now = OffsetDateTime::now_utc();
        let (_, plan) = picked("Lunch", StatusEnd::InHalfAnHour, now);
        assert_eq!(plan.clear_at, Some(now + Duration::minutes(30)));
        assert!(plan.has_ended(now + Duration::minutes(30)));
    }

    #[test]
    fn choosing_no_end_leaves_the_words_whole() {
        let now = OffsetDateTime::now_utc();
        let (instead, plan) = picked("Counting till 10", StatusEnd::Never, now);
        assert_eq!(instead, None);
        assert_eq!(
            (plan.text.as_str(), plan.clear_at),
            ("Counting till 10", None)
        );
        assert!(plan.says(now).starts_with("Stays until you clear it"));
        assert_eq!(plan.marked(now), Marked::Choice(StatusEnd::Never));
    }

    #[test]
    fn another_end_chosen_takes_the_words_place() {
        let now = OffsetDateTime::now_utc();
        let (instead, plan) = picked("Lunch for 2 hours", StatusEnd::InAnHour, now);
        assert_eq!(instead.as_deref(), Some("Lunch"));
        assert_eq!(plan.text, "Lunch");
        assert_eq!(plan.clear_at, Some(now + Duration::hours(1)));
        assert_eq!(plan.from, EndFrom::Picked(StatusEnd::InAnHour));
    }

    #[test]
    fn of_an_end_picked_and_one_written_the_newer_counts() {
        let now = OffsetDateTime::now_utc();
        let mut ending = Ending::default();
        let (hour, never) = (StatusEnd::InAnHour, StatusEnd::Never);
        ending.pick(hour, "", None, now);
        ending.follow("Lunch", None, now);
        assert_eq!(ending.from, EndFrom::Picked(hour), "only words");
        ending.follow("Lunch for 30 min", None, now);
        assert_eq!(ending.from, EndFrom::Words);
        ending.pick(never, "Lunch for 30 min", None, now);
        ending.follow("Long lunch for 30 min", None, now);
        assert_eq!(
            ending.from,
            EndFrom::Picked(never),
            "words before it changed"
        );
        ending.follow("Long lunch for 20 min", None, now);
        assert_eq!(ending.from, EndFrom::Words);
        ending.follow("Long lunch", None, now);
        assert!(ending.is_kept(), "written, then taken out");
    }

    #[test]
    fn a_status_from_before_keeps_its_words_and_end() {
        let now = OffsetDateTime::now_utc();
        let old = saved("Back until midnight", None);
        for same in ["Back until midnight", "🌙 Back until midnight"] {
            let (_, plan) = typed(same, Some(&old), now);
            assert_eq!((plan.text.as_str(), plan.clear_at), (same, None));
        }
        let (_, changed) = typed("Home until midnight", Some(&old), now);
        assert_eq!(changed.text, "Home");
        assert_eq!(changed.from, EndFrom::Words);
    }

    #[test]
    fn new_words_keep_the_end_and_once_its_passed_they_say_so() {
        let now = OffsetDateTime::now_utc();
        let at = now + Duration::minutes(20);
        let old = saved("Lunch", Some(at));
        let (_, plan) = typed("Coffee", Some(&old), now);
        assert_eq!(plan.clear_at, Some(at));
        assert!(!plan.has_ended(now));
        assert!(plan.has_ended(at), "not set again without an end");
        assert!(plan.says(at).starts_with("It ended "), "{}", plan.says(at));
    }

    #[test]
    fn what_it_says_changes_at_its_end_or_at_midnight() {
        let now = OffsetDateTime::now_utc();
        let tonight = StatusEnd::EndOfToday.at(now).expect("a moment");
        let going = |at| typed("Done", Some(&saved("Done", at)), now).1;
        let soon = now + Duration::seconds(1);
        assert_eq!(going(Some(soon)).says_until(now), Some(soon.min(tonight)));
        let next_week = Some(now + Duration::days(7));
        assert_eq!(going(next_week).says_until(now), Some(tonight));
        assert_eq!(going(None).says_until(now), None);
    }

    #[test]
    fn the_end_of_today_is_marked_as_the_choice_it_was() {
        let now = OffsetDateTime::now_utc();
        let tonight = StatusEnd::EndOfToday.at(now);
        let (_, plan) = typed("Done", Some(&saved("Done", tonight)), now);
        assert_eq!(plan.marked(now), Marked::Choice(StatusEnd::EndOfToday));
        assert_eq!(plan.says(now), "Goes at midnight.");
    }

    #[test]
    fn without_an_end_it_says_how_to_write_one() {
        let now = OffsetDateTime::now_utc();
        let (_, plan) = typed("Lunch", None, now);
        assert_eq!(plan.says(now), "Write “until 17:00” and it goes by itself.");
        assert_eq!(plan.marked(now), Marked::Choice(StatusEnd::Never));
    }
}
