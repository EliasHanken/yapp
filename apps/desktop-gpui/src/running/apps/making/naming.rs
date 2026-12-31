//! What people write to a bot that answers, worked out from its name while that's typed, and what
//! there's to say of it before anything is made.

use yapp_app_manifest::bounds::NAME_CHARS;
use yapp_app_manifest::developer::{reserved_word_in, unsupported_letter};
use yapp_app_manifest::is_name;
use yapp_client_core::commands::builtin_commands;
use yapp_domain::command_name;
use yapp_protocol::interactions::CommandDto;

/// Longer ones are a lot to write each time.
const LONG: usize = 16;

/// What there's to do before it has a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoCommand {
    /// It has no name yet.
    Unnamed,
    /// No letter of its name can be in one.
    NotFromName,
    /// What was typed can't be one.
    Wrong,
}

impl NoCommand {
    pub(super) fn says(self) -> &'static str {
        match self {
            NoCommand::Unnamed => "Give it a name.",
            NoCommand::NotFromName => {
                "Say what people write, in the letters a to z: its name has none of them."
            }
            NoCommand::Wrong => {
                "What people write is one word, up to 32 of the letters a to z, digits, - and _."
            }
        }
    }
}

/// What people write to a bot called `name`, without the `/`: what was `typed` for it, else its
/// name in plain letters.
pub(super) fn command(name: &str, typed: &str) -> Result<String, NoCommand> {
    let typed = typed.trim();
    let typed = typed.strip_prefix('/').unwrap_or(typed).to_lowercase();
    match (name.trim().is_empty(), typed.is_empty()) {
        (true, _) => Err(NoCommand::Unnamed),
        (false, true) => command_name(name).ok_or(NoCommand::NotFromName),
        (false, false) if is_name(&typed) => Ok(typed),
        (false, false) => Err(NoCommand::Wrong),
    }
}

/// Whether `name` is longer than one can be, and what to do.
pub(super) fn too_long(name: &str) -> Option<String> {
    let over = name.trim().chars().count().checked_sub(NAME_CHARS)?;
    (over > 0).then(|| {
        format!("That name is {over} too long: it can have up to {NAME_CHARS} letters and spaces.")
    })
}

/// Why the server won't take `name`, as far as that's known here. It knows more: how its own
/// bots are called. Whoever runs the server may use any word (`any`).
pub(super) fn refused(name: &str, any: bool) -> Option<String> {
    if let Some(why) = too_long(name) {
        return Some(why);
    }
    if any {
        return None;
    }
    if unsupported_letter(name).is_some() {
        return Some(
            "A name can have Latin, Greek and Cyrillic letters, digits, spaces and emoji for now."
                .to_owned(),
        );
    }
    reserved_word_in(name).map(|word| {
        format!("A name can't have \"{word}\" in it, so that nobody takes it for YAPP's own.")
    })
}

/// What to know about `command`, which can be used all the same: who has it too, of `others`.
pub(super) fn awkward(command: &str, others: &[CommandDto]) -> Option<String> {
    // The app's own, wherever some of them are offered.
    let own = builtin_commands(false, true, true);
    if own.iter().any(|own| own.name == command) {
        return Some(format!(
            "YAPP has a /{command} of its own. People would have to pick one each time, so \
             another word is easier."
        ));
    }
    if let Some(other) = others.iter().find(|other| other.name == command) {
        return Some(format!(
            "{} has /{command} too. People would have to pick one each time, so another word is \
             easier.",
            other.bot.display_name
        ));
    }
    (command.len() > LONG)
        .then(|| "That's a lot to write each time. A shorter word is easier.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_people_write_follows_the_name_until_something_else_is_typed() {
        for (name, typed, expected) in [
            ("Plants", "", Ok("plants")),
            ("Treningsøkt på lørdag", "", Ok("treningsokt-pa-lordag")),
            ("Treningsøkt på lørdag", "trening", Ok("trening")),
            ("Plants", " /Water ", Ok("water")),
            ("Бегуны", "", Err(NoCommand::NotFromName)),
            ("Бегуны", "run", Ok("run")),
            ("Plants", "two words", Err(NoCommand::Wrong)),
            ("Plants", "løp", Err(NoCommand::Wrong)),
            ("  ", "run", Err(NoCommand::Unnamed)),
        ] {
            assert_eq!(
                command(name, typed).as_deref().map_err(|e| *e),
                expected,
                "{name} {typed}"
            );
        }
    }

    #[test]
    fn a_name_that_wont_be_taken_says_why() {
        assert_eq!(refused("Plants", false), None);
        assert!(refused("跑步", false).is_some_and(|why| why.contains("Cyrillic")));
        assert!(refused("YAPP official", false).is_some_and(|why| why.contains("YAPP's own")));
        assert_eq!(refused("YAPP official", true), None);
        // Counted in letters, not in bytes.
        assert_eq!(refused(&"ø".repeat(NAME_CHARS), true), None);
        assert!(
            refused(&"ø".repeat(NAME_CHARS + 2), true).is_some_and(|why| why.contains("2 too"))
        );
    }

    #[test]
    fn a_word_that_others_have_or_that_is_long_is_said() {
        assert_eq!(awkward("plants", &[]), None);
        assert!(awkward("poll", &[]).is_some_and(|why| why.contains("of its own")));
        assert!(awkward("treningsokt-pa-lordag", &[]).is_some_and(|why| why.contains("shorter")));
    }
}
