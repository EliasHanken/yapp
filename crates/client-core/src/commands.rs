//! Apps' slash commands in the composer (M3 slice 5): which ones match what's being
//! typed, and whether a draft is a command to send as an interaction rather than a
//! message. Pure, so the app's views only draw what these say.

use yapp_domain::InstallationId;
use yapp_protocol::interactions::CommandDto;

/// How many commands are suggested at most.
pub const MAX_SUGGESTED: usize = 8;

/// The name being typed after a `/` at the very start of a draft, before any space:
/// `Some("po")` for `/po`, `Some("")` for `/`. `None` once the name is done or the draft
/// isn't a command.
pub fn command_being_typed(text: &str) -> Option<&str> {
    let name = text.strip_prefix('/')?;
    (!name.contains(char::is_whitespace)).then_some(name)
}

/// Commands whose name starts with `query`, case ignored, in the server's order (by
/// bot), at most [`MAX_SUGGESTED`].
pub fn matching_commands<'a>(query: &str, commands: &'a [CommandDto]) -> Vec<&'a CommandDto> {
    let query = query.to_lowercase();
    commands
        .iter()
        .filter(|c| c.name.starts_with(&query))
        .take(MAX_SUGGESTED)
        .collect()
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
#[derive(Debug, Clone, Copy)]
pub enum Offered<'a> {
    Nothing,
    /// Those matching the `/name` being typed.
    Suggestions(&'a [CommandDto]),
    /// Those sharing the name used, to pick the one meant: nothing runs until one is.
    Choice(&'a [CommandDto]),
}

/// Taking the first suggestion (Tab, or Enter on an unfinished name).
#[derive(Debug, PartialEq, Eq)]
pub enum Completion<'a> {
    /// The draft becomes this command.
    Take(&'a CommandDto),
    /// Several apps have its name: never one of them silently, the person picks.
    Choose(Vec<&'a CommandDto>),
}

/// Take the first of `suggested`, unless another of the channel's `commands` has its
/// name: then those are offered to choose from.
pub fn complete<'a>(
    suggested: &'a [CommandDto],
    commands: &'a [CommandDto],
) -> Option<Completion<'a>> {
    let first = suggested.first()?;
    let same: Vec<&CommandDto> = commands.iter().filter(|c| c.name == first.name).collect();
    Some(if same.len() > 1 {
        Completion::Choose(same)
    } else {
        Completion::Take(first)
    })
}

/// What Enter does with a draft in the channel's composer.
#[derive(Debug, PartialEq, Eq)]
pub enum Enter<'a> {
    /// Commands are suggested: take this one, the first, as Tab does.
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
    match offered {
        Offered::Suggestions(suggested) => match complete(suggested, commands) {
            Some(Completion::Take(command)) => return Enter::Complete(command),
            Some(Completion::Choose(found)) => return Enter::Choose(found),
            None => {}
        },
        Offered::Choice(found) if !found.is_empty() => {
            return Enter::Choose(found.iter().collect());
        }
        Offered::Choice(_) | Offered::Nothing => {}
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
    fn suggestions_match_the_start_of_the_name() {
        let all = [
            command("poll", "Poll"),
            command("pin", "Pins"),
            command("roll", "Dice"),
        ];
        let names = |q: &str| -> Vec<String> {
            matching_commands(q, &all)
                .into_iter()
                .map(|c| c.name.clone())
                .collect()
        };
        assert_eq!(names("p"), ["poll", "pin"]);
        assert_eq!(names("PO"), ["poll"]);
        assert_eq!(names(""), ["poll", "pin", "roll"]);
        assert!(names("x").is_empty());
        let many: Vec<CommandDto> = (0..12).map(|i| command(&format!("c{i}"), "B")).collect();
        assert_eq!(matching_commands("c", &many).len(), MAX_SUGGESTED);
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

    fn suggested(query: &str, all: &[CommandDto]) -> Vec<CommandDto> {
        matching_commands(query, all).into_iter().cloned().collect()
    }

    #[test]
    fn enter_completes_an_unfinished_name_and_never_posts_an_unknown_one() {
        let all = [command("poll", "Poll"), command("roll", "Dice")];
        let po = suggested("po", &all);
        assert_eq!(
            on_enter("/po", &all, None, Offered::Suggestions(&po)),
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
        let po = suggested("po", &all);
        let Enter::Choose(found) = on_enter("/po", &all, None, Offered::Suggestions(&po)) else {
            panic!("a name two apps have is chosen, not completed");
        };
        assert_eq!(found, [&all[0], &all[1]]);
        assert_eq!(
            complete(&po, &all),
            Some(Completion::Choose(vec![&all[0], &all[1]])),
            "Tab too"
        );

        // Enter again with the choice open: still nothing sent, the choice stays.
        let choice: Vec<CommandDto> = found.into_iter().cloned().collect();
        let again = on_enter("/po", &all, None, Offered::Choice(&choice));
        assert_eq!(again, Enter::Choose(vec![&choice[0], &choice[1]]));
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
        let pom = suggested("pom", &all);
        assert_eq!(
            on_enter("/pom", &all, None, Offered::Suggestions(&pom)),
            Enter::Complete(&all[2])
        );
    }
}
