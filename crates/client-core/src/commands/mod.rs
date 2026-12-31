//! Slash commands in the composer: the app's own (`/poll`, #161) and apps' (M3 slice 5).
//! Whether a draft is a command rather than a message, and what Tab and Enter do with
//! the list of commands open over it (#163's rules: a name several have is never
//! guessed, the person picks). Which commands match what's typed is the composer's
//! action engine (`composer::sources`). A command being written shows as a chip with
//! a hint ([`line`]); a name nothing here has is caught before it's posted
//! ([`spelling`]). Pure, so the app's views only draw what these say.

use std::ops::Range;

mod line;
mod options;
mod spelling;

pub use line::{command_text, command_typed, ghost, unchipped, usage_parts};
pub use options::{Candidate, Known, OptionForm, PICK_A_TIME, QUICK_TIMES};
pub use spelling::{UnknownCommand, closest, unknown_command};

use yapp_domain::InstallationId;
use yapp_protocol::interactions::CommandDto;

/// The name being typed after a `/` at the very start of a draft, before any space:
/// `Some("po")` for `/po`, `Some("")` for `/`. `None` once the name is done, for `//`
/// (a literal slash), or when the draft isn't a command.
pub fn command_being_typed(text: &str) -> Option<&str> {
    let name = text.strip_prefix('/')?;
    (!name.contains(char::is_whitespace) && !name.starts_with('/')).then_some(name)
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

/// What follows a command's `/name` in a draft (trimmed): `Lunch?` for `/poll Lunch?`.
pub fn args_of(text: &str) -> &str {
    match name_range(text) {
        Some(range) => text[range.end..].trim(),
        None => text.trim(),
    }
}

/// One of the app's own commands: built in, offered wherever you write (a channel, a
/// conversation, and a thread when it works there), whatever apps are installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinCommand {
    pub name: &'static str,
    /// What it does, in a few words, beside its name in the list.
    pub description: &'static str,
    /// What may follow its name, as the list shows it; empty when nothing does.
    pub usage: &'static str,
    /// Whether it works in a thread's composer too.
    pub in_threads: bool,
}

/// `/poll`: ask the people here a question (#161).
pub const POLL: BuiltinCommand = BuiltinCommand {
    name: "poll",
    description: "Ask the channel",
    usage: "<question>",
    in_threads: true,
};

/// `/gif`: find a GIF to send. Not in a thread, whose composer sends text only.
pub const GIF: BuiltinCommand = BuiltinCommand {
    name: "gif",
    description: "Find a GIF to send",
    usage: "",
    in_threads: false,
};

/// `/event`: plan something in this channel (`events.v1`). Only where you may.
pub const EVENT: BuiltinCommand = BuiltinCommand {
    name: "event",
    description: "Plan something here",
    usage: "<name>",
    in_threads: false,
};

/// `/play`: ask the people here to a game (`games.card.v1`). Only where you may.
pub const PLAY: BuiltinCommand = BuiltinCommand {
    name: "play",
    description: "Ask the channel to a game",
    usage: "<game>",
    in_threads: false,
};

/// The app's own commands.
pub const BUILTIN_COMMANDS: &[BuiltinCommand] = &[POLL, GIF];

/// Those that work in a thread's composer.
pub const THREAD_COMMANDS: &[BuiltinCommand] = &[POLL];

/// The app's own commands where you may make an event, ask people to a game, or both.
const COMMANDS_WITH_EVENTS: &[BuiltinCommand] = &[POLL, EVENT, GIF];
const COMMANDS_WITH_GAMES: &[BuiltinCommand] = &[POLL, PLAY, GIF];
const COMMANDS_WITH_BOTH: &[BuiltinCommand] = &[POLL, EVENT, PLAY, GIF];

/// The app's own commands where you write: in a thread (`in_thread`) or not, and with
/// `/event` if you may make one there (`events`), and `/play` if you may ask people to a game
/// there (`games`).
pub fn builtin_commands(in_thread: bool, events: bool, games: bool) -> &'static [BuiltinCommand] {
    match (in_thread, events, games) {
        (true, ..) => THREAD_COMMANDS,
        (false, true, true) => COMMANDS_WITH_BOTH,
        (false, true, false) => COMMANDS_WITH_EVENTS,
        (false, false, true) => COMMANDS_WITH_GAMES,
        (false, false, false) => BUILTIN_COMMANDS,
    }
}

/// An app here and the commands it has, as the composer's + menu lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppWithCommands<'a> {
    pub installation_id: InstallationId,
    /// Its bot's name: what the app is called here.
    pub name: &'a str,
    /// Its commands' names, in the order it declared them.
    pub commands: Vec<&'a str>,
}

/// Each app among `commands` once, in the order they're listed, with its commands.
pub fn apps_of(commands: &[CommandDto]) -> Vec<AppWithCommands<'_>> {
    let mut apps: Vec<AppWithCommands<'_>> = Vec::new();
    for command in commands {
        match apps
            .iter_mut()
            .find(|a| a.installation_id == command.installation_id)
        {
            Some(app) => app.commands.push(&command.name),
            None => apps.push(AppWithCommands {
                installation_id: command.installation_id,
                name: &command.bot.display_name,
                commands: vec![&command.name],
            }),
        }
    }
    apps
}

/// A command a draft can name: the app's own, or an app's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command<'a> {
    Builtin(&'a BuiltinCommand),
    App(&'a CommandDto),
}

impl Command<'_> {
    pub fn name(&self) -> &str {
        match self {
            Command::Builtin(b) => b.name,
            Command::App(c) => &c.name,
        }
    }
}

/// The commands you may use where you write: the app's own and those of the apps there.
#[derive(Debug, Clone, Copy, Default)]
pub struct Commands<'a> {
    pub builtins: &'a [BuiltinCommand],
    pub apps: &'a [CommandDto],
}

impl<'a> Commands<'a> {
    pub fn new(builtins: &'a [BuiltinCommand], apps: &'a [CommandDto]) -> Self {
        Commands { builtins, apps }
    }

    /// Every command called `name`: the app's own first.
    pub fn named(&self, name: &str) -> Vec<Command<'a>> {
        let builtins = self.builtins.iter().filter(|b| b.name == name);
        let apps = self.apps.iter().filter(|c| c.name == name);
        builtins
            .map(Command::Builtin)
            .chain(apps.map(Command::App))
            .collect()
    }
}

/// A command picked from a list: which one, by installation for an app's (two apps may
/// declare the same name), none for the app's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickedCommand {
    pub installation_id: Option<InstallationId>,
    pub name: String,
}

impl PickedCommand {
    /// An app's command.
    pub fn of(command: &CommandDto) -> Self {
        PickedCommand {
            installation_id: Some(command.installation_id),
            name: command.name.clone(),
        }
    }

    /// One of the app's own.
    pub fn builtin(command: &BuiltinCommand) -> Self {
        PickedCommand {
            installation_id: None,
            name: command.name.to_owned(),
        }
    }

    /// The pick for `command`.
    pub fn of_command(command: Command<'_>) -> Self {
        match command {
            Command::Builtin(b) => PickedCommand::builtin(b),
            Command::App(c) => PickedCommand::of(c),
        }
    }

    /// The command it names among `commands`, if it's still offered there.
    pub fn find_in<'a>(&self, commands: Commands<'a>) -> Option<Command<'a>> {
        commands.named(&self.name).into_iter().find(|c| match c {
            Command::Builtin(_) => self.installation_id.is_none(),
            Command::App(app) => self.installation_id == Some(app.installation_id),
        })
    }
}

/// What a draft is, as far as commands go.
#[derive(Debug, PartialEq, Eq)]
pub enum DraftCommand<'a> {
    /// Not a command here: a message.
    NotOne,
    /// This command, with what follows its name (trimmed).
    Uses(Command<'a>, &'a str),
    /// More than one command has this name and none was picked: never guess (an app
    /// could claim another's name to get what people type), let the person choose.
    Ambiguous(Vec<Command<'a>>),
}

/// What `text` is, given the `commands` here and the one `picked` from a list, if
/// any: `/poll Lunch?` is `poll` with `Lunch?`. The pick counts while the draft still
/// names it and it's still offered; otherwise a name only one command has is that
/// one, and a name several have is [`DraftCommand::Ambiguous`].
pub fn draft_command<'a>(
    text: &'a str,
    commands: Commands<'a>,
    picked: Option<&PickedCommand>,
) -> DraftCommand<'a> {
    let Some(rest) = text.trim_start().strip_prefix('/') else {
        return DraftCommand::NotOne;
    };
    let (name, args) = match rest.find(char::is_whitespace) {
        Some(at) => (&rest[..at], rest[at..].trim()),
        None => (rest, ""),
    };
    let named = commands.named(name);
    let chosen = picked
        .filter(|p| p.name == name)
        .and_then(|p| p.find_in(commands));
    match (chosen, named.as_slice()) {
        (Some(c), _) => DraftCommand::Uses(c, args),
        (None, []) => DraftCommand::NotOne,
        (None, [only]) => DraftCommand::Uses(*only, args),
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
        highlighted: Command<'a>,
        chosen: bool,
    },
    /// Those sharing the name used, to pick the one meant: nothing runs until one is.
    /// The highlight starts on none of them; `highlighted` once the person moves to one.
    Choice {
        found: Vec<Command<'a>>,
        highlighted: Option<Command<'a>>,
    },
}

/// Taking a command from the list (Tab, or Enter on an unfinished name).
#[derive(Debug, PartialEq, Eq)]
pub enum Completion<'a> {
    /// The draft becomes this command.
    Take(Command<'a>),
    /// Several commands have its name: never one of them silently, the person picks.
    Choose(Vec<Command<'a>>),
}

/// Take the command highlighted in what's `offered`, unless the person didn't choose it
/// and another of the `commands` here has its name: then those are offered to choose
/// from. Nothing is taken from a choice until the person moves to one.
pub fn complete<'a>(offered: Offered<'a>, commands: Commands<'a>) -> Option<Completion<'a>> {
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
            let same = commands.named(highlighted.name());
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

/// What Enter does with a draft in a composer.
#[derive(Debug, PartialEq, Eq)]
pub enum Enter<'a> {
    /// Commands are offered: take this one, the one highlighted, as Tab does.
    Complete(Command<'a>),
    /// Send this as a message: not a command (`//text` is the literal `/text`).
    Message(&'a str),
    /// Use this command, with what follows its name.
    Use(Command<'a>, &'a str),
    /// Several commands have this name and none was picked: let the person choose.
    Choose(Vec<Command<'a>>),
    /// A `/name` nothing here has: neither sent nor posted.
    NoSuchCommand(&'a str),
}

/// What Enter does with `text`, given the `commands` here, the one `picked` from a
/// list, and the list `offered` over the composer.
pub fn on_enter<'a>(
    text: &'a str,
    commands: Commands<'a>,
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
    use Command::App;
    use yapp_domain::UserId;
    use yapp_protocol::http::UserDto;

    /// Only apps' commands, as before the app had its own.
    fn apps(all: &[CommandDto]) -> Commands<'_> {
        Commands::new(&[], all)
    }

    fn command(name: &str, bot: &str) -> CommandDto {
        CommandDto {
            installation_id: InstallationId::new(),
            name: name.into(),
            description: format!("{name} things"),
            usage: None,
            options: vec![],
            bot: UserDto {
                id: UserId::new(),
                username: format!("{bot}-bot"),
                display_name: bot.into(),
                avatar: None,
                bot: true,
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
        assert_eq!(command_being_typed("//"), None, "a literal slash");
        assert_eq!(command_being_typed("//poll"), None);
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
        assert_eq!(other.find_in(apps(&all)), Some(App(&all[1])));
        assert_eq!(other.find_in(apps(&all[..1])), None);
    }

    fn uses(d: DraftCommand<'_>) -> Option<(String, String)> {
        match d {
            DraftCommand::Uses(App(c), args) => Some((c.bot.display_name.clone(), args.to_owned())),
            DraftCommand::Uses(Command::Builtin(b), args) => {
                Some((format!("built-in {}", b.name), args.to_owned()))
            }
            _ => None,
        }
    }

    #[test]
    fn a_draft_is_a_command_only_when_it_names_one() {
        let all = [command("poll", "Poll"), command("roll", "Dice")];
        assert_eq!(
            uses(draft_command("/poll  Lunch? | Pizza ", apps(&all), None)),
            Some(("Poll".into(), "Lunch? | Pizza".into()))
        );
        assert_eq!(
            uses(draft_command("/roll", apps(&all), None)),
            Some(("Dice".into(), String::new()))
        );
        assert_eq!(
            draft_command("/pol", apps(&all), None),
            DraftCommand::NotOne
        );
        assert_eq!(
            draft_command("poll", apps(&all), None),
            DraftCommand::NotOne
        );
        assert_eq!(
            draft_command("/shrug ¯\\_(ツ)_/¯", apps(&all), None),
            DraftCommand::NotOne,
            "an unknown one is text"
        );
    }

    #[test]
    fn a_name_two_apps_have_goes_only_to_the_one_picked() {
        let all = [command("poll", "Poll"), command("poll", "Other")];
        let DraftCommand::Ambiguous(both) = draft_command("/poll secret", apps(&all), None) else {
            panic!("never guessed");
        };
        assert_eq!(both.len(), 2);
        let other = PickedCommand::of(&all[1]);
        assert_eq!(
            uses(draft_command("/poll secret", apps(&all), Some(&other))),
            Some(("Other".into(), "secret".into()))
        );
        let poll = PickedCommand::of(&all[0]);
        assert_eq!(
            uses(draft_command("/poll secret", apps(&all), Some(&poll))),
            Some(("Poll".into(), "secret".into()))
        );
        // The pick counts only while the draft names it.
        let roll = [all[0].clone(), all[1].clone(), command("roll", "Dice")];
        assert_eq!(
            uses(draft_command("/roll", apps(&roll), Some(&poll))),
            Some(("Dice".into(), String::new()))
        );
        // A pick whose app is gone is no pick.
        let gone = PickedCommand {
            installation_id: Some(InstallationId::new()),
            name: "poll".into(),
        };
        assert!(matches!(
            draft_command("/poll", apps(&all), Some(&gone)),
            DraftCommand::Ambiguous(_)
        ));
        // A pick doesn't take a name only another app has.
        let only_poll = [all[0].clone()];
        assert_eq!(
            uses(draft_command("/poll", apps(&only_poll), Some(&other))),
            Some(("Poll".into(), String::new()))
        );
    }

    /// The list over `/…` with `highlighted` lit where it started (not moved to).
    fn first(highlighted: &CommandDto) -> Offered<'_> {
        Offered::Suggestions {
            highlighted: App(highlighted),
            chosen: false,
        }
    }

    #[test]
    fn enter_completes_an_unfinished_name_and_never_posts_an_unknown_one() {
        let all = [command("poll", "Poll"), command("roll", "Dice")];
        assert_eq!(
            on_enter("/po", apps(&all), None, first(&all[0])),
            Enter::Complete(App(&all[0])),
            "as Tab"
        );
        assert!(matches!(
            on_enter("/roll 2d6", apps(&all), None, Offered::Nothing),
            Enter::Use(c, "2d6") if c.name() == "roll"
        ));
        assert_eq!(
            on_enter("/po", apps(&all), None, Offered::Nothing),
            Enter::NoSuchCommand("po")
        );
        assert_eq!(
            on_enter("/shrug ok", apps(&all), None, Offered::Nothing),
            Enter::NoSuchCommand("shrug"),
            "not posted"
        );
        assert_eq!(
            on_enter("/shrug", apps(&[]), None, Offered::Nothing),
            Enter::NoSuchCommand("shrug")
        );
        assert_eq!(
            on_enter("//shrug ok", apps(&all), None, Offered::Nothing),
            Enter::Message("/shrug ok")
        );
        assert_eq!(
            on_enter("hello /po", apps(&all), None, Offered::Nothing),
            Enter::Message("hello /po")
        );
        assert_eq!(
            on_enter("/ spaced", apps(&all), None, Offered::Nothing),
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
        let Enter::Choose(found) = on_enter("/po", apps(&all), None, first(&all[0])) else {
            panic!("a name two apps have is chosen, not completed");
        };
        assert_eq!(found, [App(&all[0]), App(&all[1])]);
        assert_eq!(
            complete(first(&all[0]), apps(&all)),
            Some(Completion::Choose(vec![App(&all[0]), App(&all[1])])),
            "Tab too"
        );

        // Enter again with the choice open and nothing moved to: still nothing sent,
        // the choice stays.
        let choice: Vec<CommandDto> = found
            .into_iter()
            .filter_map(|c| match c {
                App(c) => Some(c.clone()),
                Command::Builtin(_) => None,
            })
            .collect();
        let open = |highlighted: Option<usize>| Offered::Choice {
            found: choice.iter().map(App).collect(),
            highlighted: highlighted.map(|i| App(&choice[i])),
        };
        let again = on_enter("/po", apps(&all), None, open(None));
        assert_eq!(again, Enter::Choose(vec![App(&choice[0]), App(&choice[1])]));
        assert_eq!(
            complete(open(None), apps(&all)),
            Some(Completion::Choose(vec![App(&choice[0]), App(&choice[1])]))
        );
        // Moving to one and pressing Enter (or Tab) is the person's pick.
        assert_eq!(
            on_enter("/po", apps(&all), None, open(Some(1))),
            Enter::Complete(App(&choice[1]))
        );
        assert!(matches!(
            on_enter("/poll Lunch?", apps(&all), None, Offered::Nothing),
            Enter::Choose(c) if c.len() == 2
        ));

        // Picking one sends to that installation.
        let picked = PickedCommand::of(&choice[1]);
        let Enter::Use(App(command), "Lunch?") =
            on_enter("/poll Lunch?", apps(&all), Some(&picked), Offered::Nothing)
        else {
            panic!("the one picked is used");
        };
        assert_eq!(command.installation_id, all[1].installation_id);

        // A name only one app has completes, even among shared ones.
        assert_eq!(
            on_enter("/pom", apps(&all), None, first(&all[2])),
            Enter::Complete(App(&all[2]))
        );

        // Moving the highlight to one of the shared names is choosing it.
        let chosen = Offered::Suggestions {
            highlighted: App(&all[1]),
            chosen: true,
        };
        assert_eq!(
            on_enter("/po", apps(&all), None, chosen),
            Enter::Complete(App(&all[1]))
        );
    }

    #[test]
    fn the_built_in_poll_is_a_command_everywhere_and_never_guessed_against_an_app() {
        let none: [CommandDto; 0] = [];
        let here = Commands::new(BUILTIN_COMMANDS, &none);
        let poll = Command::Builtin(&POLL);
        assert_eq!(
            draft_command("/poll Lunch?", here, None),
            DraftCommand::Uses(poll, "Lunch?")
        );
        assert_eq!(
            on_enter("/poll", here, None, Offered::Nothing),
            Enter::Use(poll, "")
        );
        let offered = Offered::Suggestions {
            highlighted: poll,
            chosen: false,
        };
        assert_eq!(on_enter("/po", here, None, offered), Enter::Complete(poll));
        assert_eq!(
            on_enter("/xyz", here, None, Offered::Nothing),
            Enter::NoSuchCommand("xyz"),
            "an unknown name is still refused"
        );

        // An app has /poll too: listed beside it, never picked for the person.
        let app = [command("poll", "Poll")];
        let both = Commands::new(BUILTIN_COMMANDS, &app);
        assert_eq!(both.named("poll"), [poll, App(&app[0])]);
        let first = Offered::Suggestions {
            highlighted: poll,
            chosen: false,
        };
        assert_eq!(
            on_enter("/poll", both, None, first),
            Enter::Choose(vec![poll, App(&app[0])])
        );
        assert_eq!(
            on_enter("/poll Lunch?", both, None, Offered::Nothing),
            Enter::Choose(vec![poll, App(&app[0])])
        );
        let mine = PickedCommand::builtin(&POLL);
        assert_eq!(mine.find_in(both), Some(poll));
        assert_eq!(
            on_enter("/poll Lunch?", both, Some(&mine), Offered::Nothing),
            Enter::Use(poll, "Lunch?")
        );
        let theirs = PickedCommand::of(&app[0]);
        assert_eq!(
            on_enter("/poll Lunch?", both, Some(&theirs), Offered::Nothing),
            Enter::Use(App(&app[0]), "Lunch?")
        );
        assert_eq!(
            PickedCommand::builtin(&POLL).find_in(apps(&app)),
            None,
            "not offered"
        );
    }

    #[test]
    fn a_thread_offers_only_the_commands_that_work_there() {
        let names = |in_thread, events, games| -> Vec<&str> {
            let offered = builtin_commands(in_thread, events, games);
            offered.iter().map(|b| b.name).collect()
        };
        assert_eq!(names(true, true, true), ["poll"]);
        assert_eq!(names(false, false, false), ["poll", "gif"]);
        let may = "only where you may";
        assert_eq!(names(false, true, false), ["poll", "event", "gif"], "{may}");
        assert_eq!(names(false, false, true), ["poll", "play", "gif"], "{may}");
        let both = names(false, true, true);
        assert_eq!(both, ["poll", "event", "play", "gif"]);
        for b in BUILTIN_COMMANDS {
            assert_eq!(THREAD_COMMANDS.contains(b), b.in_threads, "{}", b.name);
        }
    }

    #[test]
    fn each_app_is_listed_once_with_its_commands() {
        let demo = command("roll", "Demo");
        let standup = CommandDto {
            name: "standup".into(),
            ..demo.clone()
        };
        let other = command("poll", "Polls");
        let all = [demo.clone(), other.clone(), standup];
        let apps = apps_of(&all);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Demo");
        assert_eq!(apps[0].installation_id, demo.installation_id);
        assert_eq!(apps[0].commands, ["roll", "standup"]);
        assert_eq!(apps[1].commands, ["poll"]);
        assert!(apps_of(&[]).is_empty());
    }

    #[test]
    fn the_arguments_are_what_follows_the_name() {
        assert_eq!(args_of("/poll  Lunch? "), "Lunch?");
        assert_eq!(args_of("/poll"), "");
        assert_eq!(args_of("Lunch?"), "Lunch?");
    }
}
