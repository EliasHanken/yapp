//! Apps' slash commands in the composer (M3 slice 5): which ones match what's being
//! typed, and whether a draft is a command to send as an interaction rather than a
//! message. Pure, so the app's views only draw what these say.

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

/// The command a draft uses, and what follows its name (trimmed): `/poll Lunch?` is
/// `poll` with `Lunch?`. When two apps have the same name, the first (the server lists
/// them by bot) is the one used.
pub fn parse_command<'a>(
    text: &'a str,
    commands: &'a [CommandDto],
) -> Option<(&'a CommandDto, &'a str)> {
    let rest = text.trim_start().strip_prefix('/')?;
    let (name, args) = match rest.find(char::is_whitespace) {
        Some(at) => (&rest[..at], rest[at..].trim()),
        None => (rest, ""),
    };
    let command = commands.iter().find(|c| c.name == name)?;
    Some((command, args))
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::{InstallationId, UserId};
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

    #[test]
    fn a_draft_is_a_command_only_when_it_names_one() {
        let all = [command("poll", "Poll"), command("poll", "Other")];
        let (c, args) = parse_command("/poll  Lunch? | Pizza ", &all).unwrap();
        assert_eq!(
            (c.bot.display_name.as_str(), args),
            ("Poll", "Lunch? | Pizza")
        );
        let (c, args) = parse_command("/poll", &all).unwrap();
        assert_eq!((c.name.as_str(), args), ("poll", ""));
        assert!(parse_command("/pol", &all).is_none());
        assert!(parse_command("poll", &all).is_none());
        assert!(
            parse_command("/shrug ¯\\_(ツ)_/¯", &all).is_none(),
            "an unknown one is text"
        );
    }
}
