//! What someone who sees a channel may do there
//! (docs/plans/2026-12-22-roles-and-permissions.md, slice 7). Each use is open to everyone
//! who sees the channel, or *limited*: then only to the roles listed for it, and to the owner
//! and admins. Seeing isn't one of them: that's the channel's own list.
//!
//! Reacting, voting, pressing an app's buttons and deleting your own message are no uses:
//! whoever sees a channel does those.

use serde::{Deserialize, Serialize};

use crate::ChannelMedium;

/// Roles that may be listed for one use of a channel, and as many that see it.
pub const MAX_ROLES_PER_USE: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelUse {
    /// Write: messages and edits, threads, files, polls, forwards.
    Post,
    /// Use apps' commands. Needs posting too.
    Commands,
    /// Join the voice room.
    Join,
    /// Be heard in it. This, sharing and the camera need joining too.
    Speak,
    /// Share a screen, a window or a terminal.
    Share,
    Camera,
    /// One a newer server knows.
    #[serde(other)]
    Unknown,
}

crate::known::known_unless_unknown!(ChannelUse);

impl ChannelUse {
    /// Every use, in the order the app lists them; one that needs another comes after it.
    pub const ALL: [ChannelUse; 6] = [
        ChannelUse::Post,
        ChannelUse::Commands,
        ChannelUse::Join,
        ChannelUse::Speak,
        ChannelUse::Share,
        ChannelUse::Camera,
    ];

    /// The stored and wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            ChannelUse::Post => "post",
            ChannelUse::Commands => "commands",
            ChannelUse::Join => "join",
            ChannelUse::Speak => "speak",
            ChannelUse::Share => "share",
            ChannelUse::Camera => "camera",
            ChannelUse::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<ChannelUse> {
        ChannelUse::ALL.into_iter().find(|u| u.as_str() == s)
    }

    /// What it lets someone do, in a few words.
    pub const fn words(self) -> &'static str {
        match self {
            ChannelUse::Post => "post",
            ChannelUse::Commands => "use app commands",
            ChannelUse::Join => "join",
            ChannelUse::Speak => "speak",
            ChannelUse::Share => "share a screen or terminal",
            ChannelUse::Camera => "turn their camera on",
            ChannelUse::Unknown => "do something this version doesn't know",
        }
    }

    /// What someone is told who sees the channel and may not: the server says it, and an app
    /// knows it by these words.
    pub fn refusal(self) -> String {
        format!("only some roles may {} here", self.words())
    }

    /// The use it's no good without.
    pub const fn needs(self) -> Option<ChannelUse> {
        match self {
            ChannelUse::Commands => Some(ChannelUse::Post),
            ChannelUse::Speak | ChannelUse::Share | ChannelUse::Camera => Some(ChannelUse::Join),
            ChannelUse::Post | ChannelUse::Join | ChannelUse::Unknown => None,
        }
    }

    /// Whether a channel of this medium has it: only a voice room is joined.
    pub fn is_in(self, medium: ChannelMedium) -> bool {
        match self {
            ChannelUse::Post | ChannelUse::Commands => true,
            ChannelUse::Unknown => false,
            _ => medium == ChannelMedium::Voice,
        }
    }
}

/// Some of the uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelUses(u8);

impl ChannelUses {
    pub const NONE: ChannelUses = ChannelUses(0);
    pub const ALL: ChannelUses = ChannelUses(u8::MAX);

    pub const fn has(self, one: ChannelUse) -> bool {
        self.0 & (1 << one as u8) != 0
    }

    /// What someone who sees a channel may do there: where `limited` are the uses only some
    /// have, `listed` those a role of theirs is listed for, and `runs_it` says that they're
    /// an admin or the owner, whom no limit holds.
    pub fn of(limited: ChannelUses, listed: ChannelUses, runs_it: bool) -> ChannelUses {
        let open = |u: ChannelUse| runs_it || !limited.has(u) || listed.has(u);
        ChannelUse::ALL
            .into_iter()
            .filter(|u| open(*u) && u.needs().is_none_or(open))
            .collect()
    }

    pub fn iter(self) -> impl Iterator<Item = ChannelUse> {
        ChannelUse::ALL.into_iter().filter(move |u| self.has(*u))
    }

    /// The uses stored as `names`, without those this build doesn't know.
    pub fn from_names<S: AsRef<str>>(names: &[S]) -> ChannelUses {
        (names.iter())
            .filter_map(|n| ChannelUse::parse(n.as_ref()))
            .collect()
    }
}

impl FromIterator<ChannelUse> for ChannelUses {
    fn from_iter<I: IntoIterator<Item = ChannelUse>>(uses: I) -> ChannelUses {
        let bits = uses.into_iter().fold(0, |bits, u| bits | 1 << u as u8);
        ChannelUses(bits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every set of uses.
    fn sets() -> impl Iterator<Item = ChannelUses> {
        (0..1 << ChannelUse::ALL.len()).map(ChannelUses)
    }

    #[test]
    fn nothing_limited_leaves_all_of_it_to_everyone() {
        for listed in sets() {
            let may = ChannelUses::of(ChannelUses::NONE, listed, false);
            assert_eq!(may.iter().count(), ChannelUse::ALL.len());
        }
    }

    #[test]
    fn being_listed_for_more_never_takes_anything_away() {
        for limited in sets() {
            for listed in sets() {
                let before = ChannelUses::of(limited, listed, false);
                for more in ChannelUse::ALL {
                    let with = listed.iter().chain([more]).collect();
                    let after = ChannelUses::of(limited, with, false);
                    assert!(before.iter().all(|u| after.has(u)));
                }
            }
        }
    }

    #[test]
    fn a_limit_holds_for_those_not_listed_and_for_what_needs_it() {
        for limited in sets() {
            let may = ChannelUses::of(limited, ChannelUses::NONE, false);
            for u in ChannelUse::ALL {
                let held = limited.has(u) || u.needs().is_some_and(|n| limited.has(n));
                assert_eq!(may.has(u), !held, "{u:?} with {limited:?}");
            }
            let admin = ChannelUses::of(limited, ChannelUses::NONE, true);
            assert_eq!(admin.iter().count(), ChannelUse::ALL.len());
        }
        // Listed for speaking, and not for joining: there's nobody to be heard by.
        let (join, speak) = ([ChannelUse::Join], [ChannelUse::Speak]);
        let may = ChannelUses::of(
            join.into_iter().collect(),
            speak.into_iter().collect(),
            false,
        );
        assert!(!may.has(ChannelUse::Speak));
    }

    #[test]
    fn a_use_reads_back_as_it_was_stored() {
        for u in ChannelUse::ALL {
            assert_eq!(ChannelUse::parse(u.as_str()), Some(u));
            let on_the_wire = serde_json::to_string(&u).unwrap();
            assert_eq!(on_the_wire, format!("\"{}\"", u.as_str()));
        }
        assert_eq!(ChannelUse::parse("unknown"), None);
        assert!(
            ChannelUse::ALL
                .iter()
                .all(|u| u.is_in(ChannelMedium::Voice))
        );
        assert!(!ChannelUse::Join.is_in(ChannelMedium::Text));
    }
}
