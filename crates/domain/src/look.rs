//! How a workspace looks (`look.v1`, docs/plans/2026-12-23-community-look.md): its icon and
//! its banner. Until someone chooses, an app makes both up from the workspace's id and name.
//! Its colour is one of the [`crate::ProfileColour`]s.

use serde::{Deserialize, Serialize};

use crate::text::{LineError, single_line};
use crate::{ProfileColour, WorkspaceId, spread};

/// An icon's picture: a still one of exactly this many pixels each way.
pub const ICON_SIDE: u32 = 256;
pub const MAX_ICON_BYTES: u64 = 256 * 1024;

/// A banner's picture: a still one of exactly this size.
pub const BANNER_WIDTH: u32 = 960;
pub const BANNER_HEIGHT: u32 = 320;
pub const MAX_BANNER_BYTES: u64 = 512 * 1024;

/// Most letters on an icon.
pub const MAX_ICON_LETTERS: usize = 3;

/// How long the look before this one can be put back.
pub const LAST_LOOK_DAYS: i64 = 7;

/// Most changes one person makes to a workspace's look in an hour, and to its name in a day.
pub const MAX_LOOK_CHANGES_PER_HOUR: usize = 10;
pub const MAX_NEW_NAMES_PER_DAY: usize = 5;

/// The darker shape on an icon, and of a drawn banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconShape {
    Slope,
    Moon,
    Wave,
    Band,
    Arch,
    Half,
    Bow,
    Sweep,
    Steps,
    Dots,
    Peaks,
    Stripe,
    /// One a newer server knows: drawn as if none was chosen.
    #[serde(other)]
    Unknown,
}

impl IconShape {
    /// The order is part of how an app makes an icon up: a new one goes last, and changes
    /// every icon nobody chose.
    pub const ALL: [IconShape; 12] = [
        IconShape::Slope,
        IconShape::Moon,
        IconShape::Wave,
        IconShape::Band,
        IconShape::Arch,
        IconShape::Half,
        IconShape::Bow,
        IconShape::Sweep,
        IconShape::Steps,
        IconShape::Dots,
        IconShape::Peaks,
        IconShape::Stripe,
    ];

    /// The stored and wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            IconShape::Slope => "slope",
            IconShape::Moon => "moon",
            IconShape::Wave => "wave",
            IconShape::Band => "band",
            IconShape::Arch => "arch",
            IconShape::Half => "half",
            IconShape::Bow => "bow",
            IconShape::Sweep => "sweep",
            IconShape::Steps => "steps",
            IconShape::Dots => "dots",
            IconShape::Peaks => "peaks",
            IconShape::Stripe => "stripe",
            IconShape::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<IconShape> {
        IconShape::ALL.into_iter().find(|shape| shape.as_str() == s)
    }
}

crate::known::known_unless_unknown!(IconShape);

/// The colour and the shape workspace `id` has while nobody chose any: the same for everyone,
/// and spread evenly over workspaces.
pub fn made_up_look(id: WorkspaceId) -> (ProfileColour, IconShape) {
    let (colours, shapes) = (ProfileColour::ALL, IconShape::ALL);
    let kind = spread(id.as_uuid()) as usize % (colours.len() * shapes.len());
    (colours[kind % colours.len()], shapes[kind / colours.len()])
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IconTextError {
    #[error("an icon needs a letter")]
    Empty,
    #[error("an icon has at most {MAX_ICON_LETTERS} letters")]
    TooLong,
    #[error("an icon's letters are one line, with no hidden characters")]
    Control,
    #[error("an icon's emoji is one standard emoji")]
    NotAnEmoji,
}

/// Letters someone chose for an icon: 1 to [`MAX_ICON_LETTERS`] characters, one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconLetters(String);

impl IconLetters {
    pub fn parse(input: &str) -> Result<IconLetters, IconTextError> {
        match single_line(input, MAX_ICON_LETTERS) {
            Ok(letters) => Ok(IconLetters(letters)),
            Err(LineError::Empty) => Err(IconTextError::Empty),
            Err(LineError::Control) => Err(IconTextError::Control),
            Err(LineError::TooLong) => Err(IconTextError::TooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One standard emoji for an icon, in its fully qualified form. A workspace's own can't be
/// one: it's a picture, and may be removed while the icon stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconEmoji(String);

impl IconEmoji {
    pub fn parse(input: &str) -> Result<IconEmoji, IconTextError> {
        let emoji = emojis::get(input.trim()).ok_or(IconTextError::NotAnEmoji)?;
        Ok(IconEmoji(emoji.as_str().to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everyone's app and the server make the same one up.
    #[test]
    fn a_made_up_look_stays_as_it_was() {
        let id = "01941f29-7c00-7000-8000-000000000001";
        let id: WorkspaceId = id.parse().expect("an id");
        assert_eq!(made_up_look(id), (ProfileColour::Violet, IconShape::Moon));
        let mut seen = std::collections::HashSet::new();
        for _ in 0..500 {
            seen.insert(format!("{:?}", made_up_look(WorkspaceId::new())));
        }
        assert!(seen.len() > 80, "{}", seen.len());
    }

    #[test]
    fn a_shape_is_spelled_the_same_stored_and_sent() {
        for shape in IconShape::ALL {
            assert_eq!(IconShape::parse(shape.as_str()), Some(shape));
            assert_eq!(serde_json::to_value(shape).unwrap(), shape.as_str());
        }
        assert_eq!(IconShape::parse("unknown"), None, "never stored");
        let newer: IconShape = serde_json::from_str("\"spiral\"").unwrap();
        assert_eq!(newer, IconShape::Unknown);
    }

    #[test]
    fn an_icon_has_a_few_plain_letters() {
        let letters = |s: &str| IconLetters::parse(s).map(|l| l.as_str().to_owned());
        assert_eq!(letters(" NO "), Ok("NO".into()));
        assert_eq!(letters("ÆØÅ"), Ok("ÆØÅ".into()), "characters, not bytes");
        assert_eq!(letters("  "), Err(IconTextError::Empty));
        assert_eq!(letters("ABCD"), Err(IconTextError::TooLong));
        assert_eq!(letters("A\u{202E}B"), Err(IconTextError::Control));
    }

    #[test]
    fn an_icon_has_one_standard_emoji() {
        assert_eq!(IconEmoji::parse(" 🎲 ").unwrap().as_str(), "🎲");
        for not_one in ["", "🎲🎲", "a", ":party:"] {
            assert_eq!(
                IconEmoji::parse(not_one),
                Err(IconTextError::NotAnEmoji),
                "{not_one}"
            );
        }
    }
}
