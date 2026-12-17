//! A command being written (M3 slice 11, step 1): once a draft starts with the name of
//! a command here and a space, the name becomes a chip and what follows is its
//! argument, with the command's usage as a faint hint after it. Pure, so the composer
//! only draws what these say; the name's spelling check is [`super::spelling`].

use super::{Command, Commands, DraftCommand, PickedCommand, draft_command};

/// The command a draft names, once its name is finished (a space follows it), and what
/// follows that space: `/roll 2d6` is roll with `2d6`. `None` for a name being typed, a
/// name nothing here has, or one several commands share and none was `picked` (that is
/// asked when the draft is sent, never guessed).
pub fn command_typed<'a>(
    text: &'a str,
    commands: Commands<'a>,
    picked: Option<&PickedCommand>,
) -> Option<(Command<'a>, &'a str)> {
    let rest = text.strip_prefix('/')?;
    let space = rest.find(char::is_whitespace)?;
    if space == 0 {
        return None;
    }
    match draft_command(text, commands, picked) {
        DraftCommand::Uses(command, _) => Some((command, rest[space..].trim_start())),
        DraftCommand::NotOne | DraftCommand::Ambiguous(_) => None,
    }
}

/// The draft of command `name` with `args`, as it's sent and kept: `/roll 2d6`. With
/// no argument yet it still ends in the space, so a kept draft comes back as a chip.
pub fn command_text(name: &str, args: &str) -> String {
    format!("/{name} {args}")
}

/// ⌫ before the argument: the chip turns back into text you can edit, the space after
/// the name gone as a ⌫ takes it. The text, and where the caret goes (after the name).
pub fn unchipped(name: &str, args: &str) -> (String, usize) {
    let named = format!("/{name}");
    let caret = named.len();
    (named + args, caret)
}

/// What a command takes, in parts: a bracketed group (`[dice, such as 2d6]`,
/// `<question>`) is one part, other words one part each (`who when what`).
pub fn usage_parts(usage: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = usage.trim();
    while let Some(first) = rest.chars().next() {
        let close = match first {
            '[' => Some(']'),
            '<' => Some('>'),
            _ => None,
        };
        let (part, after) = match close.and_then(|close| rest.find(close)) {
            Some(end) => (&rest[1..end], &rest[end + 1..]),
            None => {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                (&rest[..end], &rest[end..])
            }
        };
        let part = part.trim();
        if !part.is_empty() {
            parts.push(part.to_owned());
        }
        rest = after.trim_start();
    }
    parts
}

/// The faint hint after the caret while a command's argument is written: its usage
/// from the part being typed on (`2d` still shows `dice, such as 2d6`), until every
/// part has been typed and a space follows the last.
pub fn ghost(usage: &str, args: &str) -> Option<String> {
    let parts = usage_parts(usage);
    // The words finished so far: each one followed by a space.
    let done = args.split_whitespace().count().saturating_sub(usize::from(
        !args.is_empty() && !args.ends_with(char::is_whitespace),
    ));
    let left = parts.get(done..).filter(|left| !left.is_empty())?;
    Some(left.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{BUILTIN_COMMANDS, POLL};
    use yapp_domain::{InstallationId, UserId};
    use yapp_protocol::http::UserDto;
    use yapp_protocol::interactions::CommandDto;

    fn command(name: &str, bot: &str) -> CommandDto {
        CommandDto {
            installation_id: InstallationId::new(),
            name: name.into(),
            description: format!("{name} things"),
            usage: Some("[dice, such as 2d6]".into()),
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

    fn named<'a>(found: Option<(Command<'a>, &'a str)>) -> Option<(String, &'a str)> {
        found.map(|(c, args)| (c.name().to_owned(), args))
    }

    #[test]
    fn a_finished_name_of_a_command_here_becomes_a_chip() {
        let apps = [command("roll", "Demo")];
        let here = Commands::new(BUILTIN_COMMANDS, &apps);
        assert_eq!(
            named(command_typed("/roll 2d6", here, None)),
            Some(("roll".into(), "2d6"))
        );
        assert_eq!(
            named(command_typed("/roll ", here, None)),
            Some(("roll".into(), ""))
        );
        assert_eq!(
            named(command_typed("/roll   2d6 ", here, None)),
            Some(("roll".into(), "2d6 ")),
            "the spaces before the argument go, what's typed stays"
        );
        assert_eq!(
            named(command_typed("/poll Lunch?", here, None)),
            Some(("poll".into(), "Lunch?")),
            "built in too"
        );
        assert_eq!(command_typed("/roll", here, None), None, "still typing");
        assert_eq!(command_typed("/rol 2d6", here, None), None, "no such name");
        assert_eq!(command_typed("//roll 2d6", here, None), None, "a slash");
        assert_eq!(command_typed("/ roll", here, None), None);
        assert_eq!(command_typed(" /roll 2d6", here, None), None, "not first");
        assert_eq!(command_typed("roll 2d6", here, None), None);
    }

    #[test]
    fn a_name_two_apps_share_is_a_chip_only_once_picked() {
        let apps = [command("roll", "Demo"), command("roll", "Dice")];
        let here = Commands::new(&[], &apps);
        assert_eq!(
            command_typed("/roll 2d6", here, None),
            None,
            "never guessed"
        );
        let dice = PickedCommand::of(&apps[1]);
        let Some((Command::App(found), "2d6")) = command_typed("/roll 2d6", here, Some(&dice))
        else {
            panic!("the one picked");
        };
        assert_eq!(found.installation_id, apps[1].installation_id);
    }

    #[test]
    fn a_chip_and_its_argument_are_kept_as_the_text_they_stand_for() {
        assert_eq!(command_text("roll", "2d6"), "/roll 2d6");
        assert_eq!(command_text("roll", ""), "/roll ", "comes back as a chip");
        let apps = [command("roll", "Demo")];
        let here = Commands::new(&[], &apps);
        let kept = command_text("roll", "");
        assert_eq!(
            named(command_typed(&kept, here, None)),
            Some(("roll".into(), ""))
        );
    }

    #[test]
    fn backspace_before_the_argument_makes_the_chip_text_again() {
        assert_eq!(unchipped("roll", "2d6"), ("/roll2d6".into(), 5));
        assert_eq!(unchipped("roll", ""), ("/roll".into(), 5));
        assert_eq!(unchipped(POLL.name, "x"), ("/pollx".into(), 5));
    }

    #[test]
    fn usage_splits_into_its_parts() {
        assert_eq!(usage_parts("[dice, such as 2d6]"), ["dice, such as 2d6"]);
        assert_eq!(usage_parts("<question>"), ["question"]);
        assert_eq!(usage_parts("who when what"), ["who", "when", "what"]);
        assert_eq!(usage_parts(" <who>  [when] what "), ["who", "when", "what"]);
        assert_eq!(usage_parts("[unclosed bracket"), ["[unclosed", "bracket"]);
        assert!(usage_parts("").is_empty());
        assert!(usage_parts("[] <>").is_empty());
    }

    #[test]
    fn the_hint_follows_the_part_being_typed_and_goes_once_all_are() {
        let dice = "[dice, such as 2d6]";
        assert_eq!(ghost(dice, "").as_deref(), Some("dice, such as 2d6"));
        assert_eq!(
            ghost(dice, "2d").as_deref(),
            Some("dice, such as 2d6"),
            "partial"
        );
        assert_eq!(ghost(dice, "2d6 "), None, "done");
        let remind = "who when what";
        assert_eq!(ghost(remind, "").as_deref(), Some("who when what"));
        assert_eq!(ghost(remind, "@markus").as_deref(), Some("who when what"));
        assert_eq!(ghost(remind, "@markus ").as_deref(), Some("when what"));
        assert_eq!(ghost(remind, "@markus tomorrow ").as_deref(), Some("what"));
        assert_eq!(
            ghost(remind, "@markus tomorrow ship").as_deref(),
            Some("what")
        );
        assert_eq!(ghost(remind, "@markus tomorrow ship it"), None);
        assert_eq!(ghost("", ""), None, "nothing to hint");
    }
}
