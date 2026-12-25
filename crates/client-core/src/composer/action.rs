//! What the composer can offer: an action, the section it is listed under, and what
//! picking it does. Plain data, so every source (people, emoji, commands, later AI) and
//! every list (the suggestions over the composer, the ⌘J palette) share one shape.

use std::fmt;

use serde::{Deserialize, Serialize};
use yapp_domain::UserId;

use crate::commands::PickedCommand;

/// A stable name for an action, unique across sources: `person:<id>`, `emoji:👍`,
/// `app-command:<installation>:poll`. Recents and a list's highlight follow it across
/// refreshes of the results. Recents are kept between runs, so a changed key is a pick
/// forgotten.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ActionKey(String);

impl ActionKey {
    /// The key of `id` from the source named `source`.
    pub fn new(source: &str, id: impl fmt::Display) -> Self {
        ActionKey(format!("{source}:{id}"))
    }

    /// The source part: `person` for `person:<id>`.
    pub fn source(&self) -> &str {
        self.0.split(':').next().unwrap_or_default()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ActionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where an action is listed. Lists show sections in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Section {
    /// What you picked lately, shown first while nothing is typed yet.
    Recent,
    /// The app's own commands and actions (`/poll`, attach, send later), "Built in".
    Commands,
    /// Apps' slash commands.
    Apps,
    /// What the rest of the app does, in the palette over the composer.
    AppWide,
    People,
    Emoji,
    /// AI actions, once there are any (they need their own decision record first).
    Ai,
}

impl Section {
    /// Every section, in the order lists show them.
    pub const ORDER: [Section; 7] = [
        Section::Recent,
        Section::Commands,
        Section::Apps,
        Section::AppWide,
        Section::People,
        Section::Emoji,
        Section::Ai,
    ];

    /// The heading over the section.
    pub fn title(self) -> &'static str {
        match self {
            Section::Recent => "Recent",
            Section::Commands => "Built in",
            Section::Apps => "Apps",
            Section::AppWide => "Everywhere in YAPP",
            Section::People => "People",
            Section::Emoji => "Emoji",
            Section::Ai => "AI",
        }
    }
}

/// The picture beside an action. The view draws it; the model only names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Visual {
    None,
    /// A standard emoji, as typed (in your skin tone).
    Emoji(String),
    /// The workspace's custom emoji of this name.
    CustomEmoji(String),
    /// This person's avatar.
    Person(UserId),
    /// The app's own picture for one of its built-in actions.
    Symbol(Symbol),
    /// An app's tile: the initial of its bot's name.
    App(String),
}

/// The pictures of the app's built-in actions, named so any view can draw them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symbol {
    Attach,
    Emoji,
    Gif,
    Sticker,
    Mention,
    Edit,
    Reply,
    Thread,
    Clock,
    Silent,
    Poll,
    Event,
    Voice,
    PrivateVoice,
    Game,
}

/// What picking an action does to the draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Put this text in place of what's being typed (the suggestion session's range).
    Insert(String),
    /// Use this app's command: the draft names it, and it goes to this app.
    UseCommand(PickedCommand),
    /// Something the app does itself, named by the action's key: a built-in now, an AI
    /// action later. The draft doesn't change until it runs.
    Run,
}

/// One thing the composer offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub key: ActionKey,
    pub section: Section,
    /// What the list shows first: a name, `/poll <question>`, `:smile:`.
    pub label: String,
    /// What a command takes (`[dice, such as 2d6]`), shown after its name in type.
    pub usage: Option<String>,
    /// The quieter text beside it: `@ann`, what a command does.
    pub detail: Option<String>,
    /// At the end of the row: whose it is (an app's bot).
    pub trailing: Option<String>,
    pub visual: Visual,
    /// The heading it's listed under within its section, when the section splits: an
    /// app's name, so each app's commands sit together. `None` lists it under the
    /// section's own heading.
    pub heading: Option<String>,
    /// What assistive technology reads for it.
    pub spoken: String,
    /// The shortcut that does the same, as GPUI writes key bindings (`"mod-u"`).
    pub keys: Option<&'static str>,
    /// What a query is matched against, best first (a username, then a display name).
    pub terms: Vec<String>,
    /// The other words people use for it, found after any name ([`MatchKind::Also`]).
    ///
    /// [`MatchKind::Also`]: super::MatchKind::Also
    pub also: &'static str,
    pub effect: Effect,
}
