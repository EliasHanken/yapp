//! Apps' slash commands for `/name` (M3 slice 5): those of the apps in the channel,
//! with their bot's name. Only in the channel itself, never in a thread or an edit (a
//! command isn't a reply). Picking one is #163's business: see `crate::commands`.

use std::borrow::Cow;

use yapp_protocol::interactions::CommandDto;

use crate::commands::PickedCommand;
use crate::composer::{
    Action, ActionContext, ActionKey, ActionSource, Chip, Effect, Preview, Query, Section, Trigger,
    Visual,
};

/// The commands you may use in the channel, as last fetched.
pub struct AppCommands<'a> {
    pub commands: Cow<'a, [CommandDto]>,
}

impl<'a> AppCommands<'a> {
    pub fn new(commands: impl Into<Cow<'a, [CommandDto]>>) -> Self {
        AppCommands {
            commands: commands.into(),
        }
    }
}

const SOURCE: &str = "app-command";

impl ActionSource for AppCommands<'_> {
    fn actions(&self, query: Query<'_>, cx: &ActionContext) -> Vec<Action> {
        let offered = matches!(query.trigger, Trigger::Command | Trigger::Palette)
            && !cx.in_thread()
            && !matches!(cx.chip, Some(Chip::Edit(_)));
        if !offered {
            return Vec::new();
        }
        let wanted = |c: &&CommandDto| cx.only_app.is_none_or(|app| c.installation_id == app);
        self.commands
            .iter()
            .filter(wanted)
            .map(app_command_action)
            .collect()
    }

    fn preview(&self, action: &Action, _: &ActionContext) -> Option<Preview> {
        let command = self
            .commands
            .iter()
            .find(|c| command_key(c) == action.key)?;
        let mut facts = Vec::new();
        if let Some(usage) = command.usage.as_deref().filter(|u| !u.trim().is_empty()) {
            facts.push(("Usage", format!("/{} {}", command.name, usage.trim())));
        }
        facts.push((
            "App",
            format!("{} · @{}", command.bot.display_name, command.bot.username),
        ));
        Some(Preview {
            title: format!("/{}", command.name),
            body: command.description.clone(),
            facts,
            hint: None,
        })
    }
}

/// One app's command (two apps may share a name).
fn command_key(command: &CommandDto) -> ActionKey {
    ActionKey::new(
        SOURCE,
        format!("{}:{}", command.installation_id, command.name),
    )
}

/// The action for `command`: in the suggestions, and in the choice between apps that
/// share its name.
pub fn app_command_action(command: &CommandDto) -> Action {
    let usage = (command.usage.as_deref())
        .map(str::trim)
        .filter(|u| !u.is_empty());
    // The bot's username too: it's unique, its display name may not be.
    let bot = format!("{} · @{}", command.bot.display_name, command.bot.username);
    Action {
        key: command_key(command),
        section: Section::Apps,
        label: format!("/{}", command.name),
        usage: usage.map(str::to_owned),
        detail: Some(command.description.clone()),
        spoken: format!(
            "/{}{}, {}, from {bot}",
            command.name,
            usage.map(|u| format!(" {u}")).unwrap_or_default(),
            command.description
        ),
        keys: None,
        trailing: Some(bot),
        visual: Visual::App(command.bot.display_name.clone()),
        heading: Some(command.bot.display_name.clone()),
        terms: vec![command.name.clone()],
        also: "",
        effect: Effect::UseCommand(PickedCommand::of(command)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::Timeline;
    use crate::composer::sources::testing::{ask, command, in_channel, labels};
    use crate::composer::{Recents, Registry, Scope};
    use yapp_domain::{ChannelId, MessageId};

    fn message() -> crate::composer::ChipMessage {
        crate::composer::ChipMessage {
            id: MessageId::new(),
            author: "Ann".into(),
            snippet: "hi".into(),
        }
    }

    #[test]
    fn commands_match_their_name_best_first() {
        let all = [
            command("poll", "Poll"),
            command("pin", "Pins"),
            command("roll", "Dice"),
        ];
        let registry = Registry::new().with(AppCommands::new(&all[..]));
        let names = |q: &str| labels(&ask(&registry, Trigger::Command, q)).join(" ");
        assert_eq!(names("p"), "/pin /poll", "each app's together");
        assert_eq!(names("PO"), "/poll");
        assert_eq!(names("").matches('/').count(), 3);
        assert_eq!(names("ll"), "/roll /poll", "anywhere in the name");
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
        let registry = Registry::new().with(AppCommands::new(&all[..]));
        let found = ask(&registry, Trigger::Command, "poll");
        assert_eq!(found.len(), 2, "both apps listed");
        let other = found
            .iter()
            .find(|a| a.effect == Effect::UseCommand(PickedCommand::of(&all[1])))
            .expect("listed");
        assert_eq!(other.trailing.as_deref(), Some("Other · @other-bot"));
        assert_eq!(other.detail.as_deref(), Some("poll things"));
        assert_eq!(other.usage.as_deref(), Some("<what>"));
        assert_eq!(other.heading.as_deref(), Some("Other"), "under its app");
        assert_eq!(
            found.get(0).map(|a| &a.key),
            Some(&other.key),
            "Other, then Poll"
        );
        assert_ne!(found.get(1).map(|a| &a.key), Some(&other.key));
    }

    #[test]
    fn opened_for_one_app_only_its_commands_are_offered() {
        let all = [command("roll", "Dice"), command("poll", "Poll")];
        let registry = Registry::new().with(AppCommands::new(&all[..]));
        let mut cx = in_channel();
        cx.only_app = Some(all[1].installation_id);
        let query = crate::composer::Query {
            trigger: Trigger::Command,
            text: "",
        };
        let found = registry.suggest(query, &cx, &Recents::default(), Scope::All);
        assert_eq!(labels(&found), ["/poll"]);
    }

    #[test]
    fn a_command_previews_its_usage_and_app() {
        let all = [command("poll", "Poll")];
        let registry = Registry::new().with(AppCommands::new(all.to_vec()));
        let poll = ask(&registry, Trigger::Palette, "poll")
            .get(0)
            .cloned()
            .expect("offered");
        let preview = registry.preview(&poll, &in_channel()).expect("a preview");
        assert_eq!(preview.title, "/poll");
        assert_eq!(preview.body, "poll things");
        assert_eq!(
            preview.facts,
            [
                ("Usage", "/poll <what>".to_owned()),
                ("App", "Poll · @poll-bot".to_owned())
            ]
        );
        assert_eq!(preview.hint, None);
        assert_eq!(poll.visual, Visual::App("Poll".into()));
    }

    #[test]
    fn no_commands_in_a_thread_or_an_edit() {
        let all = [command("poll", "Poll")];
        let registry = Registry::new().with(AppCommands::new(&all[..]));
        let query = crate::composer::Query {
            trigger: Trigger::Command,
            text: "",
        };
        let thread = ActionContext::new(Timeline::Thread {
            channel: ChannelId::new(),
            root: MessageId::new(),
        });
        let mut editing = in_channel();
        editing.chip = Some(Chip::Edit(message()));
        let mut replying = in_channel();
        replying.chip = Some(Chip::Reply(crate::composer::Answer::here(message())));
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
