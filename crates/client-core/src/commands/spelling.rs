//! A `/name` nothing here has (M3 slice 11, step 1): `/rol 2d6` is never posted to the
//! channel by mistake. The composer says so in a quiet line, with the closest name
//! here to fix it to (Tab), when one is close enough to be a typo.

use super::{Commands, with_name};

/// Longer names are never compared: nobody mistypes those, and comparing is quadratic.
const LONGEST: usize = 32;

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

/// The name here closest to `typed`: a typo or two away (a short name, one), or one it
/// starts. The nearest wins; among equals the app's own first, then in list order.
pub fn closest<'a>(typed: &str, commands: Commands<'a>) -> Option<&'a str> {
    let typed = typed.to_lowercase();
    let length = typed.chars().count();
    if length == 0 || length > LONGEST {
        return None;
    }
    let most = if length <= 3 { 1 } else { 2 };
    let names = (commands.builtins.iter().map(|b| b.name))
        .chain(commands.apps.iter().map(|c| c.name.as_str()));
    names
        .filter(|name| name.chars().count() <= LONGEST)
        .filter_map(|name| {
            let lower = name.to_lowercase();
            let apart = distance(&typed, &lower);
            // A name cut short is what was meant, however much is missing.
            let apart = match lower.starts_with(&typed) && length >= 2 {
                true => apart.min(1),
                false => apart,
            };
            (apart <= most).then_some((apart, name))
        })
        .min_by_key(|(apart, _)| *apart)
        .map(|(_, name)| name)
}

/// How many letters to add, drop, change or swap with their neighbour to turn `a`
/// into `b` (Damerau–Levenshtein, optimal string alignment).
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let width = b.len() + 1;
    let mut d = vec![0usize; (a.len() + 1) * width];
    let at = |i: usize, j: usize| i * width + j;
    for i in 0..=a.len() {
        d[at(i, 0)] = i;
    }
    for j in 0..=b.len() {
        d[at(0, j)] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (d[at(i - 1, j)] + 1)
                .min(d[at(i, j - 1)] + 1)
                .min(d[at(i - 1, j - 1)] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(d[at(i - 2, j - 2)] + 1);
            }
            d[at(i, j)] = best;
        }
    }
    d[at(a.len(), b.len())]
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
    fn distance_counts_typos() {
        assert_eq!(distance("rol", "roll"), 1);
        assert_eq!(distance("rlol", "roll"), 1, "two letters swapped");
        assert_eq!(distance("roll", "roll"), 0);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("kitten", "sitting"), 3);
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
