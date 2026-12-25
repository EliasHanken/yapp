//! What can be asked of a machine. There's no way to run a command of your own here, and the
//! machine has the last word: it looks at each again, and says no to what isn't on its list.

use serde::Deserialize;

use crate::state::{Doing, Id};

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
