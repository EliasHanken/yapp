//! A status's icon: an emoji at the start of its text, so every version of the app shows
//! it, and one typed there counts as one.

use yapp_client_core::emoji;

/// The icons offered beside a status. Any other emoji can be typed at its start.
pub const ICONS: [&str; 13] = [
    "🎨", "🎧", "🍜", "🚆", "💻", "📚", "🏃", "🎮", "☕", "🌙", "🤒", "🏖️", "🛠️",
];

/// The icon `text` starts with, if it does, and its words.
pub fn split_icon(text: &str) -> (Option<&str>, &str) {
    let text = text.trim();
    let (first, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    match emoji::get(first) {
        Some(_) => (Some(first), rest.trim_start()),
        None => (None, text),
    }
}

/// The text of a status with `icon`, if any, before its `words`.
pub fn with_icon(icon: Option<&str>, words: &str) -> String {
    match (icon, words.trim()) {
        (None, words) => words.to_owned(),
        (Some(icon), "") => icon.to_owned(),
        (Some(icon), words) => format!("{icon} {words}"),
    }
}

/// What an icon is called, for a screen reader: "artist palette".
pub fn icon_name(icon: &str) -> &str {
    emoji::get(icon).map_or(icon, |emoji| emoji.name())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_emoji_before_the_words_is_the_icon() {
        assert_eq!(split_icon("🎨 Painting"), (Some("🎨"), "Painting"));
        assert_eq!(split_icon(" 🏖️  Away "), (Some("🏖️"), "Away"));
        assert_eq!(split_icon("🍜"), (Some("🍜"), ""));
        assert_eq!(split_icon("Painting 🎨"), (None, "Painting 🎨"));
        assert_eq!(split_icon("🎨🎧 Both"), (None, "🎨🎧 Both"));
        assert_eq!(split_icon("5 to go"), (None, "5 to go"));
        assert_eq!(split_icon(""), (None, ""));
    }

    #[test]
    fn a_status_is_put_together_as_its_taken_apart() {
        for text in ["🎨 Painting", "🍜", "Painting 🎨", ""] {
            let (icon, words) = split_icon(text);
            assert_eq!(with_icon(icon, words), text);
        }
    }

    #[test]
    fn every_icon_offered_is_one_and_has_a_name() {
        for icon in ICONS {
            assert_eq!(split_icon(icon), (Some(icon), ""));
            assert_ne!(icon_name(icon), icon);
        }
    }
}
