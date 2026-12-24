//! A `/name` nothing here has (M3 slice 11, step 1): `/rol 2d6` is never posted to the
//! channel by mistake. The composer says so in a quiet line, with the closest name
//! here to fix it to (Tab), when one is close enough to be a typo.

use super::{Commands, with_name};

/// A draft naming a command nothing here has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownCommand<'a> {
    /// The name typed, without its slash.
    pub name: &'a str,
    /// Whether a space follows it: the name is done, not still being typed.
    pub finished: bool,
    /// The closest name here, if one is close enough to be what was meant.
    pub suggestion: Option<&'a str>,
}

impl UnknownCommand<'_> {
    /// What the composer says about it.
    pub fn line(&self) -> String {
        match self.suggestion {
            Some(name) => format!("There's no /{} here. Did you mean /{name}?", self.name),
            None => format!("There's no /{} here.", self.name),
        }
    }

    /// `text` (the draft this was found in) with the suggestion in place of the name;
    /// `None` without one.
    pub fn fixed(&self, text: &str) -> Option<String> {
        self.suggestion.map(|name| with_name(text, name))
    }
}

/// The command `text` names if nothing here has it: `/rol 2d6`. `None` for a message,
/// a known name, an empty one (`/ hi`), or `//` (a literal slash).
pub fn unknown_command<'a>(text: &'a str, commands: Commands<'a>) -> Option<UnknownCommand<'a>> {
    let rest = text.trim_start().strip_prefix('/')?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..end];
    if name.is_empty() || name.starts_with('/') || !commands.named(name).is_empty() {
        return None;
    }
    Some(UnknownCommand {
        name,
        finished: end < rest.len(),
        suggestion: closest(name, commands),
    })
}

/// The name here closest to `typed` ([`yapp_domain::closest`]); among equals the app's own
/// first, then in list order.
pub fn closest<'a>(typed: &str, commands: Commands<'a>) -> Option<&'a str> {
    let names = (commands.builtins.iter().map(|b| b.name))
        .chain(commands.apps.iter().map(|c| c.name.as_str()));
    yapp_domain::closest(typed, names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::BUILTIN_COMMANDS;
    use yapp_domain::{InstallationId, UserId};
    use yapp_protocol::http::UserDto;
    use yapp_protocol::interactions::CommandDto;

    fn command(name: &str) -> CommandDto {
        CommandDto {
            installation_id: InstallationId::new(),
            name: name.into(),
            description: String::new(),
            usage: None,
            options: vec![],
            bot: UserDto {
                id: UserId::new(),
                username: "demo-bot".into(),
                display_name: "Demo".into(),
                avatar: None,
                bot: true,
            },
        }
    }

    fn apps() -> Vec<CommandDto> {
        ["roll", "standup", "remind"].map(command).to_vec()
    }

    #[test]
    fn a_typo_is_pointed_at_the_name_meant() {
        let apps = apps();
        let here = Commands::new(BUILTIN_COMMANDS, &apps);
        let typo = unknown_command("/rol 2d6", here).expect("unknown");
        assert_eq!(typo.name, "rol");
        assert!(typo.finished);
        assert_eq!(typo.suggestion, Some("roll"));
        assert_eq!(typo.line(), "There's no /rol here. Did you mean /roll?");
        assert_eq!(typo.fixed("/rol 2d6").as_deref(), Some("/roll 2d6"));

        assert_eq!(closest("stnadup", here), Some("standup"), "swapped");
        assert_eq!(closest("pol", here), Some("poll"), "built in");
        assert_eq!(closest("ROLL", here), Some("roll"), "case");
        assert_eq!(closest("stand", here), Some("standup"), "cut short");
        assert_eq!(closest("xyz", here), None, "nothing close");
        assert_eq!(closest("rl", here), None, "too far for a short name");
    }

    #[test]
    fn with_nothing_close_it_just_says_so() {
        let apps = apps();
        let here = Commands::new(BUILTIN_COMMANDS, &apps);
        let none = unknown_command("/shrug ok", here).expect("unknown");
        assert_eq!(none.suggestion, None);
        assert_eq!(none.line(), "There's no /shrug here.");
        assert_eq!(none.fixed("/shrug ok"), None);
        let typing = unknown_command("/xy", here).expect("unknown");
        assert!(!typing.finished, "still being typed");
    }

    #[test]
    fn known_names_messages_and_slashes_are_not_typos() {
        let apps = apps();
        let here = Commands::new(BUILTIN_COMMANDS, &apps);
        assert_eq!(unknown_command("/roll 2d6", here), None);
        assert_eq!(unknown_command("/poll", here), None);
        assert_eq!(unknown_command("hello /rol", here), None);
        assert_eq!(unknown_command("//rol", here), None);
        assert_eq!(unknown_command("/ rol", here), None);
        assert_eq!(unknown_command("/", here), None);
        let long = format!("/{}", "r".repeat(200));
        assert_eq!(
            unknown_command(&long, here).map(|u| u.suggestion),
            Some(None),
            "a long name is never compared"
        );
    }
}
