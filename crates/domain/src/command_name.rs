//! What people type for a bot that has a name and nothing else: "Plants" is `/plants`.

/// The longest a command's name may be, as an app's manifest has it.
pub const COMMAND_NAME_CHARS: usize = 32;

/// Whether `name` could be a command's name, or the id of a widget or of something an app asks a yes
/// for: 1 to 32 lowercase letters, digits, `-` and `_`.
pub fn is_command_name(name: &str) -> bool {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    (1..=COMMAND_NAME_CHARS).contains(&name.len()) && name.chars().all(allowed)
}

/// `name` in small letters, digits and single dashes: `Who's in?` is `who-s-in`. Letters with
/// marks lose them; other alphabets have none here, so it may be empty.
pub fn plain_letters(name: &str) -> String {
    let mut plain = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        match c {
            'a'..='z' | '0'..='9' => plain.push(c),
            'à'..='ã' | 'å' => plain.push('a'),
            'æ' | 'ä' => plain.push_str("ae"),
            'è'..='ë' => plain.push('e'),
            'ì'..='ï' => plain.push('i'),
            'ò'..='ö' | 'ø' => plain.push('o'),
            'ù'..='ü' => plain.push('u'),
            'ß' => plain.push_str("ss"),
            _ if plain.ends_with('-') || plain.is_empty() => {}
            _ => plain.push('-'),
        }
    }
    plain.truncate(plain.trim_end_matches('-').len());
    plain
}

/// The command of a bot called `name`. `None` if no letter of it can be in one: then somebody
/// has to say what people type.
pub fn command_name(name: &str) -> Option<String> {
    let mut command = plain_letters(name);
    command.truncate(COMMAND_NAME_CHARS);
    command.truncate(command.trim_end_matches('-').len());
    (!command.is_empty()).then_some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bots_name_says_what_people_type() {
        for (name, expected) in [
            ("Plants", Some("plants")),
            ("Who's in?", Some("who-s-in")),
            ("Treningsøkt på lørdag", Some("treningsokt-pa-lordag")),
            ("5-a-side", Some("5-a-side")),
            ("  Plants! 🌱 ", Some("plants")),
            ("跑步", None),
            ("!!!", None),
            ("", None),
        ] {
            assert_eq!(command_name(name).as_deref(), expected, "{name}");
        }
        let long = command_name(&"ab ".repeat(40)).unwrap_or_default();
        assert!(
            long.len() <= COMMAND_NAME_CHARS && !long.ends_with('-'),
            "{long}"
        );
    }
}
