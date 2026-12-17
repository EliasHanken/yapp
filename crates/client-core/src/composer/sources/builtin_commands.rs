//! The app's own slash commands for `/name` (#161): `/poll`, offered wherever you write
//! (a channel, a conversation, a thread), apps or not, under "Built in". Not in an
//! edit: a message being edited can't become a poll. An app's command of the same name
//! is listed beside it under its app, and #163's rules keep the two apart
//! (`crate::commands`).

use crate::commands::{BuiltinCommand, PickedCommand};
use crate::composer::{
    Action, ActionContext, ActionKey, ActionSource, Chip, Effect, Query, Section, Symbol, Trigger,
    Visual,
};

/// The app's own commands, for the `/` list.
pub struct BuiltinCommands<'a> {
    pub commands: &'a [BuiltinCommand],
}

const SOURCE: &str = "builtin-command";

impl ActionSource for BuiltinCommands<'_> {
    fn actions(&self, query: Query<'_>, cx: &ActionContext) -> Vec<Action> {
        let offered = query.trigger == Trigger::Command && !matches!(cx.chip, Some(Chip::Edit(_)));
        if !offered {
            return Vec::new();
        }
        self.commands.iter().map(builtin_command_action).collect()
    }
}

/// The action for `command`: in the `/` list, and in the choice beside an app's
/// command of the same name.
pub fn builtin_command_action(command: &BuiltinCommand) -> Action {
    Action {
        key: ActionKey::new(SOURCE, command.name),
        section: Section::Commands,
        label: format!("/{}", command.name),
        detail: Some(command.description.to_owned()),
        trailing: None,
        visual: Visual::Symbol(symbol(command)),
        spoken: format!("/{}, {}, built in", command.name, command.description),
        keys: None,
        terms: vec![command.name.to_owned()],
        effect: Effect::UseCommand(PickedCommand::builtin(command)),
    }
}

fn symbol(command: &BuiltinCommand) -> Symbol {
    match command.name {
        "poll" => Symbol::Poll,
        _ => Symbol::Edit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::Timeline;
    use crate::commands::{BUILTIN_COMMANDS, POLL};
    use crate::composer::sources::AppCommands;
    use crate::composer::sources::testing::{ask, command, in_channel, labels};
    use crate::composer::{ChipMessage, Recents, Registry, Scope};
    use yapp_domain::{ChannelId, MessageId};

    fn registry<'a>(apps: &'a [yapp_protocol::interactions::CommandDto]) -> Registry<'a> {
        Registry::new()
            .with(BuiltinCommands {
                commands: BUILTIN_COMMANDS,
            })
            .with(AppCommands::new(apps))
    }

    #[test]
    fn poll_is_listed_under_built_in_with_no_apps_at_all() {
        let none = [];
        let found = ask(&registry(&none), Trigger::Command, "");
        assert_eq!(labels(&found), ["/poll"]);
        let group = &found.groups()[0];
        assert_eq!(group.section.title(), "Built in");
        let poll = found.get(0).expect("listed");
        assert_eq!(poll.detail.as_deref(), Some("Ask the channel"));
        assert_eq!(poll.visual, Visual::Symbol(Symbol::Poll));
        assert_eq!(
            poll.effect,
            Effect::UseCommand(PickedCommand::builtin(&POLL))
        );
        assert_eq!(
            labels(&ask(&registry(&none), Trigger::Command, "po")),
            ["/poll"]
        );
        assert!(ask(&registry(&none), Trigger::Command, "xyz").is_empty());
        assert!(
            ask(&registry(&none), Trigger::Palette, "poll").is_empty(),
            "the palette has Create poll instead"
        );
    }

    #[test]
    fn an_apps_poll_is_listed_beside_it_under_its_app() {
        let apps = [command("poll", "Poll")];
        let found = ask(&registry(&apps), Trigger::Command, "poll");
        assert_eq!(labels(&found), ["/poll", "/poll <what>"]);
        assert_eq!(
            found.get(1).and_then(|a| a.trailing.as_deref()),
            Some("Poll · @poll-bot")
        );
    }

    #[test]
    fn poll_is_offered_in_threads_but_not_in_an_edit() {
        let none = [];
        let registry = registry(&none);
        let query = Query {
            trigger: Trigger::Command,
            text: "",
        };
        let thread = ActionContext::new(Timeline::Thread {
            channel: ChannelId::new(),
            root: MessageId::new(),
        });
        let mut editing = in_channel();
        editing.chip = Some(Chip::Edit(ChipMessage {
            id: MessageId::new(),
            author: "Ann".into(),
            snippet: "hi".into(),
        }));
        let found = |cx: &ActionContext| {
            registry
                .suggest(query, cx, &Recents::default(), Scope::All)
                .len()
        };
        assert_eq!(found(&thread), 1);
        assert_eq!(found(&editing), 0);
    }
}
