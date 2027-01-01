//! What can be done in the demo. The mouse, the keyboard and the hand that plays it all say the
//! same, so each does exactly what the others do.

use super::world::{Mode, Who};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    // The strip on top.
    PlayAll,
    Again,
    Feel(usize),
    Light,
    Less,
    // The field.
    Write,
    Chat,
    Ai,
    Open(Pick),
    Mode(Mode),
    Send,
    /// The one click that changes where it works.
    Elsewhere,
    // An open menu.
    Item(usize),
    Shut,
    // The work.
    Row(usize),
    Pile,
    Yes,
    No,
    Steps,
    OpenCard,
    // The page.
    Back,
    Lift(usize),
    Phone,
}

/// What is chosen from a menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Agent,
    Model,
    Where,
    Sees,
}

/// What an item of a menu chooses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Agent(Who),
    Model(usize),
    Where(Option<usize>),
    Sees(bool),
}
