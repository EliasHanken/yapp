//! The sources of composer actions there are today: people for `@`, emoji for `:`, and
//! commands for `/` (apps' and the app's own, `/poll`). Each borrows what the caller already
//! holds, so a registry is cheap to build for every keystroke.

mod app_commands;
mod builtin_commands;
mod builtins;
mod emoji;
mod people;

pub use app_commands::{AppCommands, app_command_action};
pub use builtin_commands::{BuiltinCommands, builtin_command_action};
pub use builtins::{
    ATTACH, Builtin, Builtins, CREATE_EVENT, CREATE_POLL, EDIT_LAST, EVERY_BUILTIN, GIF,
    GO_TO_MESSAGES, INSERT_EMOJI, KeyNames, MENTION, OPEN_LATEST_THREAD, PLAY_GAME, REPLY_LAST,
    SEND_LATER, SEND_SILENTLY, START_PRIVATE_ROOM, START_ROOM, STICKER, THREAD_LAST,
};
pub use emoji::Emoji;
pub use people::People;

#[cfg(test)]
pub(crate) mod testing {
    //! What the sources' tests share.

    use super::KeyNames;
    use crate::cache::Timeline;
    use crate::composer::{ActionContext, Query, Recents, Registry, Scope, Suggestions, Trigger};
    use yapp_domain::{ChannelId, InstallationId, UserId};
    use yapp_protocol::http::UserDto;
    use yapp_protocol::interactions::CommandDto;

    /// Keys as they're written, where a test isn't about them.
    pub(crate) const AS_WRITTEN: KeyNames = KeyNames {
        shown: |key| key.to_owned(),
        spoken: |key| key.to_owned(),
    };

    /// `/name <what>` from an app whose bot is called `bot`.
    pub(crate) fn command(name: &str, bot: &str) -> CommandDto {
        CommandDto {
            installation_id: InstallationId::new(),
            name: name.into(),
            description: format!("{name} things"),
            usage: Some("<what>".into()),
            options: vec![],
            bot: UserDto {
                id: UserId::new(),
                username: format!("{bot}-bot").to_lowercase(),
                display_name: bot.into(),
                avatar: None,
                bot: true,
            },
        }
    }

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
