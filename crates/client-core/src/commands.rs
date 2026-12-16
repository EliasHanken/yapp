//! Apps' slash commands in the composer (M3 slice 5): whether a draft is a command to
//! send as an interaction rather than a message, and what Tab and Enter do with the
//! list of commands open over it (#163's rules). Which commands match what's typed is
//! the composer's action engine (`composer::sources::AppCommands`). Pure, so the app's
//! views only draw what these say.

use std::ops::Range;

use yapp_domain::InstallationId;
use yapp_protocol::interactions::CommandDto;

/// The name being typed after a `/` at the very start of a draft, before any space:
/// `Some("po")` for `/po`, `Some("")` for `/`. `None` once the name is done or the draft
/// isn't a command.
pub fn command_being_typed(text: &str) -> Option<&str> {
    let name = text.strip_prefix('/')?;
    (!name.contains(char::is_whitespace)).then_some(name)
}

/// Where the `/name` a draft starts with is (after any leading space), slash included.
pub fn name_range(text: &str) -> Option<Range<usize>> {
    let start = text.len() - text.trim_start().len();
    let name = text[start..].strip_prefix('/')?;
    let end = start + 1 + name.find(char::is_whitespace).unwrap_or(name.len());
    Some(start..end)
}

/// `text` naming `name` instead of the `/name` it starts with (after any leading
/// space), keeping what follows; a space after the name when nothing does, so typing
/// goes on with its arguments. `/po` becomes `/poll `, `/poll Lunch?` stays itself.
/// Text that names no command gets it in front: `Lunch?` becomes `/poll Lunch?`.
pub fn with_name(text: &str, name: &str) -> String {
    let Some(range) = name_range(text) else {
        // No command yet: what's typed becomes its arguments.
        return format!("/{name} {}", text.trim_start());
    };
    let rest = &text[range.end..];
    let rest = if rest.is_empty() { " " } else { rest };
    format!("{}/{name}{rest}", &text[..range.start])
}

/// A command picked from the suggestions: which app's, by installation, since two apps
/// may declare the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickedCommand {
    pub installation_id: InstallationId,
    pub name: String,
}

impl PickedCommand {
    pub fn of(command: &CommandDto) -> Self {
        PickedCommand {
            installation_id: command.installation_id,
            name: command.name.clone(),
        }
    }

    /// The command it names among `commands`, if its app still offers it.
    pub fn find_in<'a>(&self, commands: &'a [CommandDto]) -> Option<&'a CommandDto> {
        commands
            .iter()
            .find(|c| c.installation_id == self.installation_id && c.name == self.name)
    }
}

/// What a draft is, as far as commands go.
#[derive(Debug, PartialEq, Eq)]
pub enum DraftCommand<'a> {
    /// Not a command of any app here: a message.
    NotOne,
    /// This command, with what follows its name (trimmed).
    Uses(&'a CommandDto, &'a str),
    /// More than one app has this name and none was picked: never guess (one app could
    /// claim another's name to get what people type), let the person choose.
    Ambiguous(Vec<&'a CommandDto>),
}

/// What `text` is, given the channel's `commands` and the one `picked` from the
/// suggestions, if any: `/poll Lunch?` is `poll` with `Lunch?`. The pick counts while
/// the draft still names it and its app still offers it; otherwise a name only one app
/// has is that app's, and a name several have is [`DraftCommand::Ambiguous`].
pub fn draft_command<'a>(
    text: &'a str,
    commands: &'a [CommandDto],
    picked: Option<&PickedCommand>,
) -> DraftCommand<'a> {
    let Some(rest) = text.trim_start().strip_prefix('/') else {
        return DraftCommand::NotOne;
    };
    let (name, args) = match rest.find(char::is_whitespace) {
        Some(at) => (&rest[..at], rest[at..].trim()),
        None => (rest, ""),
    };
    let named: Vec<&CommandDto> = commands.iter().filter(|c| c.name == name).collect();
    let chosen = picked.filter(|p| p.name == name).and_then(|p| {
        named
            .iter()
            .find(|c| c.installation_id == p.installation_id)
    });
    match (chosen, named.as_slice()) {
        (Some(c), _) => DraftCommand::Uses(c, args),
        (None, []) => DraftCommand::NotOne,
        (None, [only]) => DraftCommand::Uses(only, args),
        (None, _) => DraftCommand::Ambiguous(named),
    }
}

/// The list of commands open over the composer, if any.
#[derive(Debug, Clone)]
pub enum Offered<'a> {
    Nothing,
    /// Those matching the `/name` being typed: the one highlighted, and whether the
    /// person moved the highlight there (↑↓ or the pointer) rather than it being first.
    Suggestions {
        highlighted: &'a CommandDto,
        chosen: bool,
    },
    /// Those sharing the name used, to pick the one meant: nothing runs until one is.
    /// The highlight starts on none of them; `highlighted` once the person moves to one.
    Choice {
        found: Vec<&'a CommandDto>,
        highlighted: Option<&'a CommandDto>,
    },
}

/// Taking a command from the list (Tab, or Enter on an unfinished name).
#[derive(Debug, PartialEq, Eq)]
pub enum Completion<'a> {
    /// The draft becomes this command.
    Take(&'a CommandDto),
    /// Several apps have its name: never one of them silently, the person picks.
    Choose(Vec<&'a CommandDto>),
}

/// Take the command highlighted in what's `offered`, unless the person didn't choose it
/// and another of the channel's `commands` has its name: then those are offered to
/// choose from. Nothing is taken from a choice until the person moves to one.
pub fn complete<'a>(offered: Offered<'a>, commands: &'a [CommandDto]) -> Option<Completion<'a>> {
    match offered {
        Offered::Nothing => None,
        Offered::Suggestions {
            highlighted,
            chosen: true,
        }
        | Offered::Choice {
            highlighted: Some(highlighted),
            ..
        } => Some(Completion::Take(highlighted)),
        Offered::Suggestions {
            highlighted,
            chosen: false,
        } => {
            let same: Vec<&CommandDto> = commands
                .iter()
                .filter(|c| c.name == highlighted.name)
                .collect();
            Some(if same.len() > 1 {
                Completion::Choose(same)
            } else {
                Completion::Take(highlighted)
            })
        }
        Offered::Choice {
            found,
            highlighted: None,
        } => (!found.is_empty()).then_some(Completion::Choose(found)),
    }
}

/// What Enter does with a draft in the channel's composer.
#[derive(Debug, PartialEq, Eq)]
pub enum Enter<'a> {
    /// Commands are offered: take this one, the one highlighted, as Tab does.
    Complete(&'a CommandDto),
    /// Send this as a message: not a command (`//text` is the literal `/text`).
    Message(&'a str),
    /// Send this command, with what follows its name.
    Use(&'a CommandDto, &'a str),
    /// Several apps have this name and none was picked: let the person choose.
    Choose(Vec<&'a CommandDto>),
    /// A `/name` no app here has: neither sent nor posted.
    NoSuchCommand(&'a str),
}

/// What Enter does with `text`, given the channel's `commands`, the one `picked` from
/// the suggestions, and the list `offered` over the composer.
pub fn on_enter<'a>(
    text: &'a str,
    commands: &'a [CommandDto],
    picked: Option<&PickedCommand>,
    offered: Offered<'a>,
) -> Enter<'a> {
    match complete(offered, commands) {
        Some(Completion::Take(command)) => return Enter::Complete(command),
        Some(Completion::Choose(found)) => return Enter::Choose(found),
        None => {}
    }
    let start = text.trim_start();
    if start.starts_with("//") {
        // Drop the first slash: the second is what was meant.
        return Enter::Message(&start[1..]);
    }
    match draft_command(text, commands, picked) {
        DraftCommand::Uses(command, args) => Enter::Use(command, args),
        DraftCommand::Ambiguous(found) => Enter::Choose(found),
        DraftCommand::NotOne => match start.strip_prefix('/') {
            Some(rest) => {
                let name = rest.split(char::is_whitespace).next().unwrap_or_default();
                if name.is_empty() {
                    Enter::Message(text)
                } else {
                    Enter::NoSuchCommand(name)
                }
            }
            None => Enter::Message(text),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::UserId;
    use yapp_protocol::http::UserDto;

    fn command(name: &str, bot: &str) -> CommandDto {
        CommandDto {
            installation_id: InstallationId::new(),
            name: name.into(),
            description: format!("{name} things"),
            usage: None,
            bot: UserDto {
                id: UserId::new(),
                username: format!("{bot}-bot"),
                display_name: bot.into(),
                avatar: None,
            },
        }
    }

    #[test]
    fn a_name_is_being_typed_until_the_first_space() {
        assert_eq!(command_being_typed("/"), Some(""));
        assert_eq!(command_being_typed("/po"), Some("po"));
        assert_eq!(command_being_typed("/poll "), None);
        assert_eq!(command_being_typed("hi /poll"), None);
        assert_eq!(command_being_typed(""), None);
    }

    #[test]
    fn the_name_is_the_slash_and_what_follows_up_to_a_space() {
        assert_eq!(name_range("/poll Lunch?"), Some(0..5));
        assert_eq!(name_range("  /po"), Some(2..5));
        assert_eq!(name_range("/"), Some(0..1));
        assert_eq!(name_range("hi /poll"), None);
    }

    #[test]
    fn taking_a_command_puts_its_name_in_and_keeps_the_rest() {
        assert_eq!(with_name("/po", "poll"), "/poll ");
        assert_eq!(with_name("/", "poll"), "/poll ");
        assert_eq!(
            with_name("/poll Lunch? | Pizza", "poll"),
            "/poll Lunch? | Pizza"
        );
        assert_eq!(with_name("  /pol x", "poll"), "  /poll x");
        // Picked from the palette over what's typed: that becomes its arguments.
        assert_eq!(with_name("not one", "poll"), "/poll not one");
        assert_eq!(with_name("  lunch?\n", "poll"), "/poll lunch?\n");
        assert_eq!(with_name("", "poll"), "/poll ");
    }

    #[test]
    fn a_pick_is_found_only_while_its_app_offers_it() {
        let all = [command("poll", "Poll"), command("poll", "Other")];
        let other = PickedCommand::of(&all[1]);
        assert_eq!(other.find_in(&all), Some(&all[1]));
        assert_eq!(other.find_in(&all[..1]), None);
    }

    fn uses(d: DraftCommand<'_>) -> Option<(String, String)> {
        match d {
            DraftCommand::Uses(c, args) => Some((c.bot.display_name.clone(), args.to_owned())),
            _ => None,
        }
    }

    #[test]
    fn a_draft_is_a_command_only_when_it_names_one() {
        let all = [command("poll", "Poll"), command("roll", "Dice")];
        assert_eq!(
            uses(draft_command("/poll  Lunch? | Pizza ", &all, None)),
            Some(("Poll".into(), "Lunch? | Pizza".into()))
        );
        assert_eq!(
            uses(draft_command("/roll", &all, None)),
            Some(("Dice".into(), String::new()))
        );
        assert_eq!(draft_command("/pol", &all, None), DraftCommand::NotOne);
        assert_eq!(draft_command("poll", &all, None), DraftCommand::NotOne);
        assert_eq!(
            draft_command("/shrug ¯\\_(ツ)_/¯", &all, None),
            DraftCommand::NotOne,
            "an unknown one is text"
        );
    }

    #[test]
    fn a_name_two_apps_have_goes_only_to_the_one_picked() {
        let all = [command("poll", "Poll"), command("poll", "Other")];
        let DraftCommand::Ambiguous(both) = draft_command("/poll secret", &all, None) else {
            panic!("never guessed");
        };
        assert_eq!(both.len(), 2);
        let other = PickedCommand::of(&all[1]);
        assert_eq!(
            uses(draft_command("/poll secret", &all, Some(&other))),
            Some(("Other".into(), "secret".into()))
        );
        let poll = PickedCommand::of(&all[0]);
        assert_eq!(
            uses(draft_command("/poll secret", &all, Some(&poll))),
            Some(("Poll".into(), "secret".into()))
        );
        // The pick counts only while the draft names it.
        let roll = [all[0].clone(), all[1].clone(), command("roll", "Dice")];
        assert_eq!(
            uses(draft_command("/roll", &roll, Some(&poll))),
            Some(("Dice".into(), String::new()))
        );
        // A pick whose app is gone is no pick.
        let gone = PickedCommand {
            installation_id: InstallationId::new(),
            name: "poll".into(),
        };
        assert!(matches!(
            draft_command("/poll", &all, Some(&gone)),
            DraftCommand::Ambiguous(_)
        ));
        // A pick doesn't take a name only another app has.
        let only_poll = [all[0].clone()];
        assert_eq!(
            uses(draft_command("/poll", &only_poll, Some(&other))),
            Some(("Poll".into(), String::new()))
        );
    }

    /// The list over `/…` with `highlighted` lit where it started (not moved to).
    fn first(highlighted: &CommandDto) -> Offered<'_> {
        Offered::Suggestions {
            highlighted,
            chosen: false,
        }
    }

    #[test]
    fn enter_completes_an_unfinished_name_and_never_posts_an_unknown_one() {
        let all = [command("poll", "Poll"), command("roll", "Dice")];
        assert_eq!(
            on_enter("/po", &all, None, first(&all[0])),
            Enter::Complete(&all[0]),
            "as Tab"
        );
        assert!(matches!(
            on_enter("/roll 2d6", &all, None, Offered::Nothing),
            Enter::Use(c, "2d6") if c.name == "roll"
        ));
        assert_eq!(
            on_enter("/po", &all, None, Offered::Nothing),
            Enter::NoSuchCommand("po")
        );
        assert_eq!(
            on_enter("/shrug ok", &all, None, Offered::Nothing),
            Enter::NoSuchCommand("shrug"),
            "not posted"
        );
        assert_eq!(
            on_enter("/shrug", &[], None, Offered::Nothing),
            Enter::NoSuchCommand("shrug")
        );
        assert_eq!(
            on_enter("//shrug ok", &all, None, Offered::Nothing),
            Enter::Message("/shrug ok")
        );
        assert_eq!(
            on_enter("hello /po", &all, None, Offered::Nothing),
            Enter::Message("hello /po")
        );
        assert_eq!(
            on_enter("/ spaced", &all, None, Offered::Nothing),
            Enter::Message("/ spaced")
        );
    }

    #[test]
    fn enter_never_picks_between_apps_with_the_same_name() {
        let all = [
            command("poll", "Poll"),
            command("poll", "Other"),
            command("pomodoro", "Tomato"),
        ];
        let Enter::Choose(found) = on_enter("/po", &all, None, first(&all[0])) else {
            panic!("a name two apps have is chosen, not completed");
        };
        assert_eq!(found, [&all[0], &all[1]]);
        assert_eq!(
            complete(first(&all[0]), &all),
            Some(Completion::Choose(vec![&all[0], &all[1]])),
            "Tab too"
        );

        // Enter again with the choice open and nothing moved to: still nothing sent,
        // the choice stays.
        let choice: Vec<CommandDto> = found.into_iter().cloned().collect();
        let open = |highlighted| Offered::Choice {
            found: choice.iter().collect(),
            highlighted,
        };
        let again = on_enter("/po", &all, None, open(None));
        assert_eq!(again, Enter::Choose(vec![&choice[0], &choice[1]]));
        assert_eq!(
            complete(open(None), &all),
            Some(Completion::Choose(vec![&choice[0], &choice[1]]))
        );
        // Moving to one and pressing Enter (or Tab) is the person's pick.
        assert_eq!(
            on_enter("/po", &all, None, open(Some(&choice[1]))),
            Enter::Complete(&choice[1])
        );
        assert!(matches!(
            on_enter("/poll Lunch?", &all, None, Offered::Nothing),
            Enter::Choose(c) if c.len() == 2
        ));

        // Picking one sends to that installation.
        let picked = PickedCommand::of(&choice[1]);
        let Enter::Use(command, "Lunch?") =
            on_enter("/poll Lunch?", &all, Some(&picked), Offered::Nothing)
        else {
            panic!("the one picked is used");
        };
        assert_eq!(command.installation_id, all[1].installation_id);

        // A name only one app has completes, even among shared ones.
        assert_eq!(
            on_enter("/pom", &all, None, first(&all[2])),
            Enter::Complete(&all[2])
        );

        // Moving the highlight to one of the shared names is choosing it.
        let chosen = Offered::Suggestions {
            highlighted: &all[1],
            chosen: true,
        };
        assert_eq!(
            on_enter("/po", &all, None, chosen),
            Enter::Complete(&all[1])
        );
    }
}
