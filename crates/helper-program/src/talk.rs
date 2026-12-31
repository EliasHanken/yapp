//! What the app and the helper it started say to each other, a line of JSON for each thing. The
//! app asks on the helper's input: what to start holds a code, and others on this computer can
//! read what a program was started with.

use serde::{Deserialize, Serialize};

/// The most a line has, in bytes.
pub const LONGEST: usize = 64 * 1024;

/// Read `folder`, start nothing, and say what's in it: a [`Looked`].
pub const LOOK: &str = "app-look";
/// Keep what's in the folder going, as the [`Go`] on its input says, until that closes.
pub const RUN: &str = "app-run";

/// What's in a folder, or why it can't be used, for people to read.
pub type Looked = Result<Found, String>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    /// It's a bot that answers, not a panel.
    pub is_bot: bool,
    /// The program and what it's started with.
    pub run: Vec<String>,
    pub link: Option<FoundLink>,
}

/// What a folder says it's linked to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundLink {
    pub server: String,
    pub installation: String,
    /// It was linked in this place on this computer, and what opens it is there.
    pub here: bool,
}

/// What to keep going. It has no `Debug`, as the code is as good as a password.
#[derive(Clone, Serialize, Deserialize)]
pub struct Go {
    pub is_bot: bool,
    /// What the person said yes to: nothing else is started.
    pub run: Vec<String>,
    pub server: String,
    pub installation: String,
    /// To link the folder first.
    pub code: Option<String>,
}

/// How it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tell {
    /// A line for people.
    Says(String),
    /// The code was used.
    Linked,
    /// The server knows it, and it answers.
    Running,
    /// Trying again wouldn't help. The last there is to hear.
    Over(Over),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Over {
    /// The folder starts something else than what was said yes to.
    Changed,
    /// It runs already.
    Busy,
    /// The last lines say why.
    Said,
}
