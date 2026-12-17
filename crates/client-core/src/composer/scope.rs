//! The palette's scopes (#165): All, Commands, Apps and AI, on ⌘1–4. Data only; the
//! palette that shows them is step (b).

use super::action::Section;

/// Which sections a list includes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    Commands,
    Apps,
    Ai,
}

impl Scope {
    /// The scopes, in tab order (⌘1 is the first).
    pub const TABS: [Scope; 4] = [Scope::All, Scope::Commands, Scope::Apps, Scope::Ai];

    /// The scope on ⌘`digit`.
    pub fn from_digit(digit: u8) -> Option<Scope> {
        Scope::TABS.get(usize::from(digit).checked_sub(1)?).copied()
    }

    pub fn title(self) -> &'static str {
        match self {
            Scope::All => "All",
            Scope::Commands => "Commands",
            Scope::Apps => "Apps",
            Scope::Ai => "AI",
        }
    }

    /// Whether actions listed under `section` are in this scope.
    pub fn includes(self, section: Section) -> bool {
        match self {
            Scope::All => true,
            Scope::Commands => section == Section::Commands,
            Scope::Apps => section == Section::Apps,
            Scope::Ai => section == Section::Ai,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_1_to_4_pick_the_scopes_in_order() {
        assert_eq!(Scope::from_digit(1), Some(Scope::All));
        assert_eq!(Scope::from_digit(2), Some(Scope::Commands));
        assert_eq!(Scope::from_digit(3), Some(Scope::Apps));
        assert_eq!(Scope::from_digit(4), Some(Scope::Ai));
        assert_eq!(Scope::from_digit(0), None);
        assert_eq!(Scope::from_digit(5), None);
    }

    #[test]
    fn all_holds_every_section_and_the_others_their_own() {
        assert!(Section::ORDER.iter().all(|s| Scope::All.includes(*s)));
        assert!(Scope::Commands.includes(Section::Commands));
        assert!(!Scope::Commands.includes(Section::Apps));
        assert!(Scope::Apps.includes(Section::Apps));
        assert!(!Scope::Apps.includes(Section::People));
        assert!(Scope::Ai.includes(Section::Ai));
        assert!(!Scope::Ai.includes(Section::Emoji));
    }
}
