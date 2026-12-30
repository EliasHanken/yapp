//! The small things a profile says beyond a name and a bio (`profile_extras.v1`): a
//! status sentence, the person's local time, and a colour of their own.

use serde::{Deserialize, Serialize};

use crate::text::{LineError, only_whats_drawn, single_line};

/// Longest status sentence, in Unicode scalar values.
pub const MAX_STATUS_TEXT_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StatusTextError {
    #[error("a status can't be empty")]
    Empty,
    #[error("a status is at most {MAX_STATUS_TEXT_CHARS} characters")]
    TooLong,
    #[error("a status is one line, with no hidden characters")]
    Control,
}

/// A short sentence someone shows beside their name ("On a train until 3"): trimmed, 1
/// to [`MAX_STATUS_TEXT_CHARS`] characters, one line, with no hidden characters (the
/// display name's rules, [`crate::has_hidden_characters`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct StatusText(String);

impl StatusText {
    pub fn parse(input: &str) -> Result<Self, StatusTextError> {
        match single_line(input, MAX_STATUS_TEXT_CHARS) {
            Ok(text) => Ok(Self(text)),
            Err(LineError::Empty) => Err(StatusTextError::Empty),
            Err(LineError::Control) => Err(StatusTextError::Control),
            Err(LineError::TooLong) => Err(StatusTextError::TooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Longest name of what someone is doing, in Unicode scalar values.
pub const MAX_DOING_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DoingNameError {
    #[error("a name can't be empty")]
    Empty,
    #[error("a name is at most {MAX_DOING_NAME_CHARS} characters")]
    TooLong,
    #[error("a name is one line, with no hidden characters")]
    Control,
}

/// The name of what someone is doing, such as the game they play: trimmed, 1 to
/// [`MAX_DOING_NAME_CHARS`] characters, one line, with no hidden characters, as a
/// [`StatusText`]. It's for that person's friends only, so its `Debug` doesn't say it:
/// nothing can write it into a log by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct DoingName(String);

impl DoingName {
    pub fn parse(input: &str) -> Result<Self, DoingNameError> {
        match single_line(input, MAX_DOING_NAME_CHARS) {
            Ok(name) if only_whats_drawn(&name).trim().is_empty() => Err(DoingNameError::Empty),
            Ok(name) => Ok(Self(name)),
            Err(LineError::Empty) => Err(DoingNameError::Empty),
            Err(LineError::Control) => Err(DoingNameError::Control),
            Err(LineError::TooLong) => Err(DoingNameError::TooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for DoingName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DoingName(..)")
    }
}

/// Furthest west a UTC offset goes (UTC−12:00), in minutes.
pub const MIN_UTC_OFFSET_MINUTES: i16 = -720;
/// Furthest east (UTC+14:00, Kiribati's Line Islands), in minutes.
pub const MAX_UTC_OFFSET_MINUTES: i16 = 840;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UtcOffsetError {
    #[error(
        "a UTC offset is between {MIN_UTC_OFFSET_MINUTES} and {MAX_UTC_OFFSET_MINUTES} minutes"
    )]
    OutOfRange,
    #[error("a UTC offset is a whole number of quarter hours")]
    NotQuarterHour,
}

/// How far someone's clock is from UTC, in minutes, for showing others their local
/// time. Every offset in use today is a whole number of quarter hours (UTC+05:45 is the
/// odd one), so finer ones are refused: they'd only say more about where someone is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct UtcOffsetMinutes(i16);

impl UtcOffsetMinutes {
    pub fn new(minutes: i16) -> Result<Self, UtcOffsetError> {
        if !(MIN_UTC_OFFSET_MINUTES..=MAX_UTC_OFFSET_MINUTES).contains(&minutes) {
            return Err(UtcOffsetError::OutOfRange);
        }
        if minutes % 15 != 0 {
            return Err(UtcOffsetError::NotQuarterHour);
        }
        Ok(Self(minutes))
    }

    /// The nearest valid offset to `minutes`: a clock's offset rounded to quarter hours
    /// and kept in range.
    pub fn nearest(minutes: i32) -> Self {
        let quarters = minutes.saturating_add(7).div_euclid(15);
        let clamped = quarters.saturating_mul(15).clamp(
            i32::from(MIN_UTC_OFFSET_MINUTES),
            i32::from(MAX_UTC_OFFSET_MINUTES),
        );
        // In range of i16 by the clamp above.
        Self(i16::try_from(clamped).unwrap_or(0))
    }

    pub fn minutes(self) -> i16 {
        self.0
    }
}

/// A colour of someone's own, from a fixed set the app draws well in light and dark,
/// used where the app would otherwise pick a hue from their id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileColour {
    Amber,
    Teal,
    Blue,
    Violet,
    Rose,
    Green,
    Slate,
    Coral,
    /// A colour a newer server knows: drawn as if none was chosen.
    #[serde(other)]
    Unknown,
}

impl ProfileColour {
    pub const ALL: [ProfileColour; 8] = [
        ProfileColour::Amber,
        ProfileColour::Teal,
        ProfileColour::Blue,
        ProfileColour::Violet,
        ProfileColour::Rose,
        ProfileColour::Green,
        ProfileColour::Slate,
        ProfileColour::Coral,
    ];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            ProfileColour::Amber => "amber",
            ProfileColour::Teal => "teal",
            ProfileColour::Blue => "blue",
            ProfileColour::Violet => "violet",
            ProfileColour::Rose => "rose",
            ProfileColour::Green => "green",
            ProfileColour::Slate => "slate",
            ProfileColour::Coral => "coral",
            ProfileColour::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<ProfileColour> {
        ProfileColour::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

crate::known::known_unless_unknown!(ProfileColour);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_is_one_trimmed_line_of_at_most_80_characters() {
        assert_eq!(
            StatusText::parse("  On a train until 3 ").unwrap().as_str(),
            "On a train until 3"
        );
        assert_eq!(StatusText::parse("   "), Err(StatusTextError::Empty));
        assert_eq!(
            StatusText::parse(&"a".repeat(81)),
            Err(StatusTextError::TooLong)
        );
        assert!(
            StatusText::parse(&"é".repeat(80)).is_ok(),
            "characters, not bytes"
        );
        assert_eq!(
            StatusText::parse("two\nlines"),
            Err(StatusTextError::Control)
        );
        assert_eq!(
            StatusText::parse("evil\u{202E}txt"),
            Err(StatusTextError::Control),
            "no text-direction tricks"
        );
        assert!(StatusText::parse("👨\u{200D}👩\u{200D}👧 away").is_ok());
    }

    #[test]
    fn a_doing_name_is_one_short_line_and_never_printed() {
        let name = DoingName::parse("  Counter-Strike 2 ").unwrap();
        assert_eq!(name.as_str(), "Counter-Strike 2");
        assert!(!format!("{name:?}").contains("Counter"), "not in a log");
        assert!(DoingName::parse(&"x".repeat(64)).is_ok());
        assert_eq!(
            DoingName::parse(&"x".repeat(65)),
            Err(DoingNameError::TooLong)
        );
        for blank in [" \n ", "\u{3164}", "\u{3164} \u{3164}"] {
            assert_eq!(DoingName::parse(blank), Err(DoingNameError::Empty));
        }
        for tricky in ["Hades\nII", "Hades\u{0}", "\u{202E}sedaH", "Ha\u{200B}des"] {
            assert_eq!(DoingName::parse(tricky), Err(DoingNameError::Control));
        }
    }

    #[test]
    fn offsets_are_quarter_hours_from_minus_12_to_plus_14_hours() {
        for ok in [-720, -210, 0, 345, 840] {
            assert_eq!(UtcOffsetMinutes::new(ok).unwrap().minutes(), ok);
        }
        assert_eq!(UtcOffsetMinutes::new(-735), Err(UtcOffsetError::OutOfRange));
        assert_eq!(UtcOffsetMinutes::new(855), Err(UtcOffsetError::OutOfRange));
        assert_eq!(
            UtcOffsetMinutes::new(61),
            Err(UtcOffsetError::NotQuarterHour)
        );
    }

    #[test]
    fn a_clocks_offset_rounds_to_the_nearest_valid_one() {
        assert_eq!(UtcOffsetMinutes::nearest(60).minutes(), 60);
        assert_eq!(UtcOffsetMinutes::nearest(67).minutes(), 60);
        assert_eq!(UtcOffsetMinutes::nearest(-8).minutes(), -15);
        assert_eq!(UtcOffsetMinutes::nearest(2000).minutes(), 840);
        assert_eq!(UtcOffsetMinutes::nearest(-2000).minutes(), -720);
    }

    #[test]
    fn colours_spell_as_stored_and_newer_ones_read_as_unknown() {
        for c in ProfileColour::ALL {
            assert_eq!(ProfileColour::parse(c.as_str()), Some(c));
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(json, format!("\"{}\"", c.as_str()));
        }
        assert_eq!(ProfileColour::parse("unknown"), None);
        let newer: ProfileColour = serde_json::from_str("\"mint\"").unwrap();
        assert_eq!(newer, ProfileColour::Unknown);
    }
}
