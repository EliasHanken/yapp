//! The rest of the app in ⇧⌘J, after what the composer does: the same list as ⌘K, so
//! either finds everything.

use yapp_client_core::composer::{
    Action, ActionContext, ActionKey, ActionSource, Effect, Preview, Query, Section, Trigger,
    Visual,
};

use super::{Command, Here, offered};

const SOURCE: &str = "app";

/// The app's actions that aren't the composer's, for its palette.
pub(crate) struct AppWide<'a> {
    pub(crate) here: &'a Here,
}

impl Command {
    /// Its name in the composer's palette and among the recent picks.
    fn key(self) -> ActionKey {
        ActionKey::new(SOURCE, self.label())
    }

    /// The app's action that `key` names, if it's one of them.
    pub(crate) fn of(key: &ActionKey) -> Option<Command> {
        Command::ALL.into_iter().find(|c| c.key() == *key)
    }
}

/// Whether the composer's own list has it already, under the same name.
fn composers_too(command: Command) -> bool {
    matches!(
        command,
        Command::InComposer(_) | Command::StartRoom | Command::StartPrivateRoom
    )
}

impl ActionSource for AppWide<'_> {
    fn actions(&self, query: Query<'_>, _: &ActionContext) -> Vec<Action> {
        if query.trigger != Trigger::Palette {
            return Vec::new();
        }
        offered(self.here)
            .filter(|c| !composers_too(*c))
            .map(action)
            .collect()
    }

    fn preview(&self, action: &Action, _: &ActionContext) -> Option<Preview> {
        let command = Command::of(&action.key)?;
        Some(Preview {
            title: command.label().to_owned(),
            body: "Anywhere in the app, not only in what you're writing. What you've typed \
                   stays as it is."
                .to_owned(),
            facts: Vec::new(),
            hint: None,
        })
    }
}

fn action(command: Command) -> Action {
    let name = command.label();
    Action {
        key: command.key(),
        section: Section::AppWide,
        label: name.to_owned(),
        usage: None,
        detail: None,
        trailing: None,
        // Drawn with the command's own icon (`Command::of`).
        visual: Visual::None,
        heading: None,
        spoken: name.to_owned(),
        keys: command.keys(),
        terms: vec![name.to_owned()],
        also: command.words(),
        effect: Effect::Run,
    }
}
