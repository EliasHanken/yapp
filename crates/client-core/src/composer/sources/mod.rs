//! The sources of composer actions there are today: people for `@`, emoji for `:`, and
//! commands for `/` (apps' and the app's own). Each borrows what the caller already
//! holds, so a registry is cheap to build for every keystroke.

mod app_commands;
mod builtins;
mod emoji;
mod people;

pub use app_commands::{AppCommands, app_command_action};
pub use builtins::{Builtin, Builtins, SEND_LATER, SEND_SILENTLY};
pub use emoji::Emoji;
pub use people::People;

#[cfg(test)]
pub(crate) mod testing {
    //! What the sources' tests share.

    use crate::cache::Timeline;
    use crate::composer::{ActionContext, Query, Recents, Registry, Scope, Suggestions, Trigger};
    use yapp_domain::ChannelId;

    pub(crate) fn in_channel() -> ActionContext {
        ActionContext::new(Timeline::Channel(ChannelId::new()))
    }

    /// What `registry` lists for `text` after `trigger` in a channel.
    pub(crate) fn ask(registry: &Registry<'_>, trigger: Trigger, text: &str) -> Suggestions {
        let query = Query { trigger, text };
        registry.suggest(query, &in_channel(), &Recents::default(), Scope::All)
    }

    pub(crate) fn labels(found: &Suggestions) -> Vec<&str> {
        found.iter().map(|a| a.label.as_str()).collect()
    }
}
