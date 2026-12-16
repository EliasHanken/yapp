//! Apps' slash commands for `/name` (M3 slice 5): those of the apps in the channel,
//! with their bot's name. Only in the channel itself, never in a thread or an edit (a
//! command isn't a reply). Picking one is #163's business: see `crate::commands`.

use yapp_protocol::interactions::CommandDto;

use crate::commands::PickedCommand;
use crate::composer::{
    Action, ActionContext, ActionKey, ActionSource, Chip, Effect, Query, Section, Trigger, Visual,
};

/// The commands you may use in the channel, as last fetched.
pub struct AppCommands<'a> {
    pub commands: &'a [CommandDto],
}

impl ActionSource for AppCommands<'_> {
    fn actions(&self, query: Query<'_>, cx: &ActionContext) -> Vec<Action> {
        let offered = matches!(query.trigger, Trigger::Command | Trigger::Palette)
            && !cx.in_thread()
            && !matches!(cx.chip, Some(Chip::Edit(_)));
        if !offered {
            return Vec::new();
        }
        self.commands.iter().map(app_command_action).collect()
    }
}

/// The action for `command`: in the suggestions, and in the choice between apps that
/// share its name.
pub fn app_command_action(command: &CommandDto) -> Action {
    let usage = command.usage.as_deref().unwrap_or_default();
    // The bot's username too: it's unique, its display name may not be.
    let bot = format!("{} · @{}", command.bot.display_name, command.bot.username);
    Action {
        key: ActionKey::new(
            "app-command",
            format!("{}:{}", command.installation_id, command.name),
        ),
        section: Section::Apps,
        label: format!("/{} {usage}", command.name).trim_end().to_owned(),
        detail: Some(command.description.clone()),
        spoken: format!(
            "/{} {usage}, {}, from {bot}",
            command.name, command.description
        ),
        trailing: Some(bot),
        visual: Visual::None,
        terms: vec![command.name.clone()],
        effect: Effect::UseCommand(PickedCommand::of(command)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::Timeline;
    use crate::composer::sources::testing::{ask, in_channel, labels};
    use crate::composer::{Recents, Registry, Scope};
    use yapp_domain::{ChannelId, InstallationId, MessageId, UserId};
    use yapp_protocol::http::UserDto;

    fn command(name: &str, bot: &str) -> CommandDto {
        CommandDto {
            installation_id: InstallationId::new(),
            name: name.into(),
            description: format!("{name} things"),
            usage: Some("<what>".into()),
            bot: UserDto {
                id: UserId::new(),
                username: format!("{bot}-bot").to_lowercase(),
                display_name: bot.into(),
                avatar: None,
            },
        }
    }

    #[test]
    fn commands_match_their_name_best_first() {
        let all = [
            command("poll", "Poll"),
            command("pin", "Pins"),
            command("roll", "Dice"),
        ];
        let registry = Registry::new().with(AppCommands { commands: &all });
        let names = |q: &str| labels(&ask(&registry, Trigger::Command, q)).join(" ");
        assert_eq!(names("p"), "/poll <what> /pin <what>");
        assert_eq!(names("PO"), "/poll <what>");
        assert_eq!(names("").matches('/').count(), 3);
        assert_eq!(
            names("ll"),
            "/poll <what> /roll <what>",
            "anywhere in the name"
        );
        assert_eq!(names("x"), "");
        assert_eq!(
            ask(&registry, Trigger::Palette, "ro").len(),
            1,
            "in the palette too"
        );
        assert!(ask(&registry, Trigger::Mention, "p").is_empty());
    }

    #[test]
    fn a_command_shows_its_bot_and_picks_its_own_app() {
        let all = [command("poll", "Poll"), command("poll", "Other")];
        let registry = Registry::new().with(AppCommands { commands: &all });
        let found = ask(&registry, Trigger::Command, "poll");
        assert_eq!(found.len(), 2, "both apps listed");
        let other = found.get(1).expect("listed");
        assert_eq!(other.trailing.as_deref(), Some("Other · @other-bot"));
        assert_eq!(other.detail.as_deref(), Some("poll things"));
        assert_eq!(other.effect, Effect::UseCommand(PickedCommand::of(&all[1])));
        assert_ne!(found.get(0).map(|a| &a.key), Some(&other.key));
    }

    #[test]
    fn no_commands_in_a_thread_or_an_edit() {
        let all = [command("poll", "Poll")];
        let registry = Registry::new().with(AppCommands { commands: &all });
        let query = crate::composer::Query {
            trigger: Trigger::Command,
            text: "",
        };
        let thread = ActionContext::new(Timeline::Thread {
            channel: ChannelId::new(),
            root: MessageId::new(),
        });
        let mut editing = in_channel();
        editing.chip = Some(Chip::Edit(MessageId::new()));
        let mut replying = in_channel();
        replying.chip = Some(Chip::Reply(MessageId::new()));
        let found = |cx: &ActionContext| {
            registry
                .suggest(query, cx, &Recents::default(), Scope::All)
                .len()
        };
        assert_eq!(found(&thread), 0);
        assert_eq!(found(&editing), 0);
        assert_eq!(
            found(&replying),
            1,
            "a reply in the channel can be a command"
        );
    }
}
