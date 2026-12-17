//! The one trait every source of composer actions implements: people, emoji, commands,
//! and later AI. A new source is one more implementation, registered with the
//! [`Registry`](super::Registry); no list changes to show it.

use super::action::Action;
use super::context::ActionContext;
use super::preview::Preview;

/// What opened the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// `@name`: people.
    Mention,
    /// `:code`: emoji.
    Emoji,
    /// `/name` at the start of a draft: commands.
    Command,
    /// The ⌘J palette: anything.
    Palette,
}

/// What's being asked for: the text typed after the trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Query<'q> {
    pub trigger: Trigger,
    pub text: &'q str,
}

/// A source of actions.
pub trait ActionSource {
    /// The actions it offers for `query` in `cx`, in its own order (ties keep it). It
    /// may leave out what can't match to stay cheap, and offer nothing for triggers that
    /// aren't its own; matching and ranking are the registry's.
    fn actions(&self, query: Query<'_>, cx: &ActionContext) -> Vec<Action>;

    /// What running `action` (one of its own) would do, for the palette's preview pane.
    /// `None` for actions of other sources, and when there's nothing to show.
    fn preview(&self, _action: &Action, _cx: &ActionContext) -> Option<Preview> {
        None
    }
}
