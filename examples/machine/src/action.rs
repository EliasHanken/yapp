//! What can be asked of a machine. There's no way to run a command of your own here, and the
//! machine has the last word: it looks at each again, and says no to what isn't on its list.

use serde::Deserialize;

use crate::state::{Doing, Id};

/// The route of the buttons that ask for one ([`Action::button`]).
pub const BUTTON: &str = "do";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Restart(Id),
    Backup(Id),
    /// Give it so many GB of memory, and restart it.
    Memory(Id, u8),
    /// Bring out its next version.
    Deploy(Id),
    /// Go back to the version before.
    Back(Id),
}

impl Action {
    pub fn program(&self) -> &Id {
        match self {
            Action::Restart(id)
            | Action::Backup(id)
            | Action::Memory(id, _)
            | Action::Deploy(id)
            | Action::Back(id) => id,
        }
    }

    /// The id of a button for it: `do:memory:minecraft:6`.
    pub fn button(&self) -> String {
        self.words().join(":")
    }

    /// What a button asks for, from what comes after its route: `memory:minecraft:6`.
    pub fn of_button(data: &str) -> Option<Action> {
        let words: Vec<&str> = data.split(':').collect();
        let (what, id, more) = match words[..] {
            [what, id] => (what, id.parse().ok()?, None),
            [what, id, more] => (what, id.parse().ok()?, Some(more)),
            _ => return None,
        };
        match (what, more) {
            ("restart", None) => Some(Action::Restart(id)),
            ("backup", None) => Some(Action::Backup(id)),
            ("memory", Some(gb)) => Some(Action::Memory(id, gb.parse().ok()?)),
            ("deploy", None) => Some(Action::Deploy(id)),
            ("back", None) => Some(Action::Back(id)),
            _ => None,
        }
    }

    /// How the machine is asked for it.
    pub(crate) fn words(&self) -> Vec<String> {
        let what = match self {
            Action::Restart(_) => "restart",
            Action::Backup(_) => "backup",
            Action::Memory(..) => "memory",
            Action::Deploy(_) => "deploy",
            Action::Back(_) => "back",
        };
        let mut words = vec!["do".to_owned(), what.to_owned(), self.program().to_string()];
        if let Action::Memory(_, gb) = self {
            words.push(gb.to_string());
        }
        words
    }
}

/// What a machine says when it's asked.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    /// It's being done now.
    Began(Doing),
    /// Nothing began: this is being done with that program already.
    Busy(Doing),
    /// Nothing began, and this sentence says why.
    No(String),
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn a_button_asks_for_what_it_was_made_for_and_for_nothing_else() {
        let id = || "my-game".parse::<Id>().unwrap();
        for action in [
            Action::Restart(id()),
            Action::Backup(id()),
            Action::Memory(id(), 6),
            Action::Deploy(id()),
            Action::Back(id()),
        ] {
            let button = action.button();
            let (route, data) = button.split_once(':').unwrap();
            assert_eq!(route, BUTTON);
            assert_eq!(Action::of_button(data), Some(action));
        }
        for bad in [
            "",
            "restart",
            "restart:",
            "restart:a;ls",
            "restart:a:6",
            "memory:a",
            "memory:a:600",
            "memory:a:6:7",
            "remove:a",
        ] {
            assert_eq!(Action::of_button(bad), None, "{bad:?}");
        }
    }
}
