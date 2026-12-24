//! Events in a channel (docs/plans/2026-12-22-events.md): what one is called, when it is
//! as written, how long, who may make one, and how long before it someone is reminded.
//!
//! When an event starts is kept as it was written: a day, a clock time and the name of a
//! time zone. The server works the real moment out from those, so 20:00 in London stays
//! 20:00 in London when its clocks change.

use serde::{Deserialize, Serialize};
use time::{Date, Time};

use crate::text::{LineError, single_line};
use crate::welcome::{WelcomeTextError, plain_text};
use crate::{Power, Standing};

/// Longest name, in Unicode scalar values.
pub const MAX_EVENT_NAME_CHARS: usize = 80;
/// Longest text, in Unicode scalar values.
pub const MAX_EVENT_TEXT_CHARS: usize = 1000;
const MAX_EVENT_TEXT_LINES: usize = 30;
/// Shortest time an event may last.
pub const MIN_EVENT_MINUTES: u32 = 5;
/// Longest time an event may last: a week, for a convention.
pub const MAX_EVENT_MINUTES: u32 = 7 * 24 * 60;
/// The most events one person may have coming up in a workspace.
pub const MAX_EVENTS_PER_PERSON: i64 = 10;
/// The most events a workspace may have coming up.
pub const MAX_EVENTS_PER_WORKSPACE: i64 = 100;
/// The longest zone name there is has 32 characters.
const MAX_ZONE_CHARS: usize = 64;

/// What's wrong with an event.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EventError {
    #[error("an event needs a name")]
    NoName,
    #[error("an event's name is at most {MAX_EVENT_NAME_CHARS} characters")]
    NameTooLong,
    #[error("an event's name must be a single line")]
    NameNotOneLine,
    #[error(transparent)]
    Text(#[from] WelcomeTextError),
    #[error("an event lasts between {MIN_EVENT_MINUTES} minutes and 7 days")]
    BadLength,
    #[error("that isn't a time zone this server knows")]
    UnknownZone,
    #[error("that isn't a date an event can be on")]
    NoSuchTime,
}

/// An event's name: one line, not blank, trimmed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EventName(String);

impl EventName {
    pub fn parse(input: &str) -> Result<EventName, EventError> {
        match single_line(input, MAX_EVENT_NAME_CHARS) {
            Ok(name) => Ok(EventName(name)),
            Err(LineError::Empty) => Err(EventError::NoName),
            Err(LineError::Control) => Err(EventError::NameNotOneLine),
            Err(LineError::TooLong) => Err(EventError::NameTooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What an event is about, in a few lines; may be empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct EventText(String);

impl EventText {
    pub fn parse(input: &str) -> Result<EventText, EventError> {
        let what = "an event's text";
        let text = plain_text(input, what, MAX_EVENT_TEXT_CHARS, MAX_EVENT_TEXT_LINES)?;
        Ok(EventText(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How long an event lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EventMinutes(u32);

impl EventMinutes {
    pub fn new(minutes: u32) -> Result<EventMinutes, EventError> {
        match (MIN_EVENT_MINUTES..=MAX_EVENT_MINUTES).contains(&minutes) {
            true => Ok(EventMinutes(minutes)),
            false => Err(EventError::BadLength),
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

/// The name of a time zone, as `Europe/Oslo`. Only its spelling is checked here: whether
/// there is such a zone is for whoever has the zones' rules.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ZoneName(String);

impl ZoneName {
    pub fn parse(input: &str) -> Result<ZoneName, EventError> {
        let spelled = !input.is_empty()
            && !input.starts_with('/')
            && input.len() <= MAX_ZONE_CHARS
            && input
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'));
        match spelled {
            true => Ok(ZoneName(input.to_owned())),
            false => Err(EventError::UnknownZone),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The place it's named after, as people say it: `America/New_York` is New York.
    pub fn place(&self) -> String {
        let last = self.0.rsplit('/').next().unwrap_or(&self.0);
        last.replace('_', " ")
    }
}

/// When an event starts, as its maker wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EventTime {
    pub day: Date,
    pub clock: Time,
    pub zone: ZoneName,
}

impl EventTime {
    /// The event called `name` in one line, for apps that don't show events:
    /// "Board games, Fri 8 January 2027 at 20:00 (London)". It names nobody, whatever the
    /// name says: an event pings no one.
    pub fn line(&self, name: &EventName) -> String {
        let weekday = &self.day.weekday().to_string()[..3];
        format!(
            "{}, {weekday} {} {} {} at {:02}:{:02} ({})",
            name.as_str().replace('@', "＠"),
            self.day.day(),
            self.day.month(),
            self.day.year(),
            self.clock.hour(),
            self.clock.minute(),
            self.zone.place()
        )
    }
}

/// How long before an event someone wants to be reminded of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemindBefore {
    #[default]
    TenMinutes,
    Hour,
    Day,
    /// Not at all.
    Never,
    /// A choice a newer server knows: shown as unknown, never sent back.
    #[serde(other)]
    Unknown,
}

impl RemindBefore {
    pub const ALL: [RemindBefore; 4] = [
        RemindBefore::TenMinutes,
        RemindBefore::Hour,
        RemindBefore::Day,
        RemindBefore::Never,
    ];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            RemindBefore::TenMinutes => "ten_minutes",
            RemindBefore::Hour => "hour",
            RemindBefore::Day => "day",
            RemindBefore::Never => "never",
            RemindBefore::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<RemindBefore> {
        RemindBefore::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

crate::known::known_unless_unknown!(RemindBefore);

/// Who may make an event in a workspace, of those who may write in the channel: its
/// owner's and admins' choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventMakers {
    /// Everyone who may write there (the default).
    #[default]
    Everyone,
    /// Those who manage events ([`crate::Switch::ManageEvents`]): moderators, admins and
    /// the owner, and whom a workspace gives it to.
    Moderators,
    /// A choice a newer server knows: shown as unknown, never sent back.
    #[serde(other)]
    Unknown,
}

impl EventMakers {
    pub const ALL: [EventMakers; 2] = [EventMakers::Everyone, EventMakers::Moderators];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            EventMakers::Everyone => "everyone",
            EventMakers::Moderators => "moderators",
            EventMakers::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<EventMakers> {
        EventMakers::ALL.into_iter().find(|c| c.as_str() == s)
    }

    /// Whether `who` may make one, where they may write.
    pub fn include(self, who: &Standing) -> bool {
        match self {
            EventMakers::Everyone => true,
            EventMakers::Moderators => who.may(Power::ManageEvents),
            EventMakers::Unknown => false,
        }
    }
}

crate::known::known_unless_unknown!(EventMakers);

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;
    use crate::{Role, mentioned_names};

    fn at(zone: &str) -> EventTime {
        EventTime {
            day: date!(2027 - 01 - 08),
            clock: time!(20:00),
            zone: ZoneName::parse(zone).unwrap(),
        }
    }

    #[test]
    fn an_older_app_reads_what_when_and_where_the_clock_is() {
        let name = EventName::parse("  Board games ").unwrap();
        assert_eq!(
            at("Europe/London").line(&name),
            "Board games, Fri 8 January 2027 at 20:00 (London)"
        );
        assert!(at("America/New_York").line(&name).ends_with("(New York)"));
        assert!(at("UTC").line(&name).ends_with("(UTC)"));
    }

    #[test]
    fn a_name_with_an_at_pings_nobody() {
        let name = EventName::parse("Drinks with @bob").unwrap();
        let line = at("Europe/Oslo").line(&name);
        assert!(mentioned_names(&line).is_empty(), "{line}");
    }

    #[test]
    fn names_texts_and_lengths_are_bounded() {
        assert_eq!(EventName::parse(" "), Err(EventError::NoName));
        assert_eq!(EventName::parse("a\nb"), Err(EventError::NameNotOneLine));
        assert!(EventName::parse(&"é".repeat(80)).is_ok());
        assert_eq!(
            EventName::parse(&"a".repeat(81)),
            Err(EventError::NameTooLong)
        );
        assert_eq!(EventText::parse(" \n").unwrap().as_str(), "");
        assert_eq!(
            EventText::parse("Bring dice.\r\nAnd snacks. ")
                .unwrap()
                .as_str(),
            "Bring dice.\nAnd snacks."
        );
        assert!(EventText::parse(&"a".repeat(1001)).is_err());
        assert!(EventMinutes::new(4).is_err() && EventMinutes::new(5).is_ok());
        assert!(EventMinutes::new(7 * 24 * 60).is_ok());
        assert!(EventMinutes::new(7 * 24 * 60 + 1).is_err());
    }

    #[test]
    fn a_zone_is_only_ever_a_name() {
        for good in ["Europe/Oslo", "Etc/GMT+5", "America/Port-au-Prince", "UTC"] {
            assert_eq!(ZoneName::parse(good).unwrap().as_str(), good);
        }
        for bad in [
            "",
            "/etc/localtime",
            "../etc/passwd",
            "Europe/Oslo\0",
            "a b",
            &"a".repeat(65),
        ] {
            assert_eq!(ZoneName::parse(bad), Err(EventError::UnknownZone));
        }
    }

    #[test]
    fn who_may_make_one_follows_the_choice() {
        let may = |who: EventMakers| {
            [Role::Member, Role::Moderator, Role::Admin, Role::Owner]
                .map(|r| who.include(&Standing::built_in(r)))
        };
        assert_eq!(may(EventMakers::Everyone), [true; 4]);
        assert_eq!(may(EventMakers::Moderators), [false, true, true, true]);
        assert_eq!(may(EventMakers::Unknown), [false; 4]);
    }

    #[test]
    fn every_choice_reads_back_from_its_spelling() {
        for who in EventMakers::ALL {
            assert_eq!(EventMakers::parse(who.as_str()), Some(who));
            assert_eq!(serde_json::to_value(who).unwrap(), who.as_str());
        }
        for before in RemindBefore::ALL {
            assert_eq!(RemindBefore::parse(before.as_str()), Some(before));
            assert_eq!(serde_json::to_value(before).unwrap(), before.as_str());
        }
        assert_eq!(RemindBefore::parse("unknown"), None, "never stored");
        assert_eq!(EventMakers::parse("unknown"), None, "never stored");
    }
}
