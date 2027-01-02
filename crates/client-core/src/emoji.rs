//! Emoji for pickers and `:shortcode:` typing (M1.5 slice 2): search by name and
//! shortcode, the shortcode being typed, and this device's recents and skin tone. The
//! data is the `emojis` crate's Unicode table: nothing is fetched.

use std::ops::Range;

pub use emojis::{Emoji, Group, SkinTone, UnicodeVersion, get};

use crate::client::ClientHandle;
use crate::error::Result;

/// How many recently used emoji are kept.
pub const RECENT_LIMIT: usize = 24;
/// A shortcode needs this many characters after the colon before it's looked up.
pub const SHORTCODE_MIN: usize = 2;

/// The newest emoji a picker offers. The `emojis` table runs ahead of the system emoji
/// fonts, which draw anything newer as a "?" box: Unicode 17 is what macOS 27 draws.
/// Emoji in messages from elsewhere are still shown as they are.
pub const NEWEST: UnicodeVersion = UnicodeVersion::new(17, 0);

/// The newest flag a picker offers. The Windows app draws flags in a bundled Twemoji 14
/// font, because Windows' emoji font has none (`apps/desktop-gpui/src/flags.rs`), so a
/// newer flag (Sark, Unicode 16) shows there as its letters.
#[cfg(windows)]
pub const NEWEST_FLAG: UnicodeVersion = UnicodeVersion::new(14, 0);
/// The newest flag a picker offers: as [`NEWEST`] where the system's emoji font has flags.
#[cfg(not(windows))]
pub const NEWEST_FLAG: UnicodeVersion = NEWEST;

const RECENT_KEY: &str = "emoji.recent";
const TONE_KEY: &str = "emoji.skin_tone";
const SHORT_KEY: &str = "emoji.short";

/// The short ones people type without thinking, and what each becomes. One that is often
/// meant otherwise, as `8)` and `:/` are, isn't here.
pub const SHORT: [(&str, &str); 16] = [
    (":)", "🙂"),
    (":-)", "🙂"),
    (":D", "😄"),
    (";)", "😉"),
    (";-)", "😉"),
    (":(", "🙁"),
    (":-(", "🙁"),
    (":'(", "😢"),
    (":P", "😛"),
    (":p", "😛"),
    (":O", "😮"),
    (":o", "😮"),
    ("xD", "😆"),
    ("XD", "😆"),
    ("<3", "❤️"),
    ("</3", "💔"),
];

/// The skin tones a picker offers, with their names.
pub const TONES: [(SkinTone, &str); 6] = [
    (SkinTone::Default, "default"),
    (SkinTone::Light, "light"),
    (SkinTone::MediumLight, "medium-light"),
    (SkinTone::Medium, "medium"),
    (SkinTone::MediumDark, "medium-dark"),
    (SkinTone::Dark, "dark"),
];

/// Emoji matching `query` (name words and shortcodes, case ignored), best first: an
/// exact shortcode, then shortcodes and name words that start with it, then any that
/// contain it. Table order within each rank. Empty for a blank query.
pub fn search(query: &str, limit: usize) -> Vec<&'static Emoji> {
    let q = query.trim().trim_matches(':').to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut ranked: Vec<(u8, &'static Emoji)> = emojis::iter()
        .filter(|e| drawable(e))
        .filter_map(|e| rank(e, &q).map(|r| (r, e)))
        .collect();
    ranked.sort_by_key(|(r, _)| *r);
    ranked.into_iter().take(limit).map(|(_, e)| e).collect()
}

/// Emoji the words of `name` bring to mind, one for each word and `limit` at most, in the
/// order of the words. Only whole words count, and none of the flags: not every system
/// draws those. Of a long name only the start is looked at.
pub fn fitting(name: &str, limit: usize) -> Vec<&'static Emoji> {
    let mut found: Vec<&'static Emoji> = Vec::new();
    let start: String = name.chars().take(START).collect();
    for word in start.split(|c: char| !c.is_alphanumeric()) {
        let word = word.to_lowercase();
        if word.chars().count() < 3 || SMALL_WORDS.contains(&word.as_str()) {
            continue;
        }
        let one = word.strip_suffix('s').filter(|one| one.len() > 2);
        let fits = (std::iter::once(word.as_str()).chain(one)).find_map(named);
        if let Some(emoji) = fits.filter(|e| !found.contains(e)) {
            found.push(emoji);
        }
        if found.len() == limit {
            break;
        }
    }
    found
}

/// How many characters of a name are looked at.
const START: usize = 64;

/// Words in a name that say nothing about it, though some emoji's names have them.
const SMALL_WORDS: [&str; 12] = [
    "the", "and", "for", "with", "our", "your", "not", "from", "without", "over", "new", "all",
];

/// The emoji called `word`, or the first with it as a word of its name.
fn named(word: &str) -> Option<&'static Emoji> {
    let offered = || emojis::iter().filter(|e| drawable(e) && e.group() != Group::Flags);
    let is_word = |name: &str| {
        name.split(|c: char| !c.is_alphanumeric())
            .any(|w| w.eq_ignore_ascii_case(word))
    };
    offered()
        .find(|e| e.shortcodes().any(|code| code == word) || e.name().eq_ignore_ascii_case(word))
        .or_else(|| offered().find(|e| is_word(e.name()) || e.shortcodes().any(is_word)))
}

fn rank(e: &Emoji, q: &str) -> Option<u8> {
    let name = e.name().to_lowercase();
    if e.shortcodes().any(|s| s == q) {
        Some(0)
    } else if e.shortcodes().any(|s| s.starts_with(q))
        || name.split([' ', '-']).any(|w| w.starts_with(q))
    {
        Some(1)
    } else if e.shortcodes().any(|s| s.contains(q)) || name.contains(q) {
        Some(2)
    } else {
        None
    }
}

/// The `:shortcode` being typed just before `cursor` in `text`: its byte range (colon
/// included) and the code without the colon. Only at the start or after whitespace, and
/// at least [`SHORTCODE_MIN`] characters of `a-z`, `0-9`, `_`, `+` or `-`.
pub fn shortcode_at(text: &str, cursor: usize) -> Option<(Range<usize>, &str)> {
    let before = text.get(..cursor)?;
    let colon = before.rfind(':')?;
    let code = &before[colon + 1..];
    let opens_word = before[..colon]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    let well_formed = code.chars().count() >= SHORTCODE_MIN
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'));
    (opens_word && well_formed).then_some((colon..cursor, code))
}

/// A known `:shortcode:` whose closing colon is just before `cursor`: its byte range
/// (both colons) and the emoji, to replace it with as you type.
pub fn closed_shortcode_at(text: &str, cursor: usize) -> Option<(Range<usize>, &'static Emoji)> {
    let inner = cursor.checked_sub(1)?;
    if text.get(inner..cursor)? != ":" {
        return None;
    }
    let (range, code) = shortcode_at(text, inner)?;
    let emoji = emojis::get_by_shortcode(code).filter(|e| drawable(e))?;
    Some((range.start..cursor, emoji))
}

/// One of [`SHORT`] that ends at `end`: its byte range, and its emoji to replace it with.
/// Only as a word by itself, and never in code.
pub fn short_at(text: &str, end: usize) -> Option<(Range<usize>, &'static str)> {
    let (before, after) = text.split_at_checked(end)?;
    let start = before
        .char_indices()
        .rfind(|(_, c)| c.is_whitespace())
        .map_or(0, |(at, c)| at + c.len_utf8());
    let (_, emoji) = SHORT.iter().find(|(short, _)| *short == &before[start..])?;
    let ends_word = after.chars().next().is_none_or(char::is_whitespace);
    // Behind a backtick that isn't closed yet it's code too, or about to be.
    let line = before.rfind('\n').map_or(0, |at| at + 1);
    let in_backticks = before[line..].matches('`').count() % 2 == 1;
    let plain = ends_word && !in_backticks && !crate::format::in_code_block(text, end);
    plain.then_some((start..end, *emoji))
}

/// A category's emoji, in table order.
pub fn in_group(group: Group) -> impl Iterator<Item = &'static Emoji> {
    group.emojis().filter(|e| drawable(e))
}

fn drawable(e: &Emoji) -> bool {
    let newest = if e.group() == Group::Flags {
        NEWEST_FLAG
    } else {
        NEWEST
    };
    e.unicode_version() <= newest
}

/// `emoji` in `tone`, where it has skin tones; otherwise as it is.
pub fn in_tone(emoji: &'static Emoji, tone: SkinTone) -> &'static Emoji {
    emoji.with_skin_tone(tone).unwrap_or(emoji)
}

/// `recents` after using `used`: it moves to the front, the oldest fall off.
pub fn remember(recents: &[String], used: &str) -> Vec<String> {
    std::iter::once(used.to_owned())
        .chain(recents.iter().filter(|r| *r != used).cloned())
        .take(RECENT_LIMIT)
        .collect()
}

impl ClientHandle {
    /// Emoji you used on this device, newest first.
    pub fn recent_emoji(&self) -> Vec<&'static Emoji> {
        self.recent_strings()
            .iter()
            .filter_map(|s| emojis::get(s))
            .collect()
    }

    fn recent_strings(&self) -> Vec<String> {
        let stored = self.shared.cache.pref(RECENT_KEY).ok().flatten();
        stored
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    /// Note that you used `emoji`, for [`ClientHandle::recent_emoji`].
    pub async fn note_emoji_used(&self, emoji: &str) -> Result<()> {
        let recents = remember(&self.recent_strings(), emoji);
        let json = serde_json::to_string(&recents).expect("strings serialize");
        self.shared.cache.set_pref(RECENT_KEY, &json).await
    }

    /// Whether `:)` and the other [`SHORT`] ones become emoji as you write (they do until
    /// that's turned off).
    pub fn short_emoji(&self) -> bool {
        let stored = self.shared.cache.pref(SHORT_KEY).ok().flatten();
        stored.as_deref() != Some("off")
    }

    pub async fn set_short_emoji(&self, on: bool) -> Result<()> {
        let stored = if on { "on" } else { "off" };
        self.shared.cache.set_pref(SHORT_KEY, stored).await
    }

    /// The skin tone you picked on this device.
    pub fn skin_tone(&self) -> SkinTone {
        let stored = self.shared.cache.pref(TONE_KEY).ok().flatten();
        TONES
            .iter()
            .find(|(_, name)| stored.as_deref() == Some(*name))
            .map_or(SkinTone::Default, |(tone, _)| *tone)
    }

    pub async fn set_skin_tone(&self, tone: SkinTone) -> Result<()> {
        let name = TONES
            .iter()
            .find(|(t, _)| *t == tone)
            .map_or("default", |(_, name)| name);
        self.shared.cache.set_pref(TONE_KEY, name).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_names_words_bring_emoji_to_mind() {
        let of = |name| -> Vec<&str> { fitting(name, 3).iter().map(|e| e.as_str()).collect() };
        assert_eq!(of("Coffee club")[0], "☕");
        assert!(of("Night Owls").contains(&"🦉"), "one of many counts too");
        assert_eq!(of("owl, OWL & Owls"), ["🦉"], "each once");
        assert_eq!(of("The of and"), [""; 0]);
        assert_eq!(of("Vlaggenmast"), [""; 0]);
        assert_eq!(of("Norway"), [""; 0], "no flags");
        assert_eq!(fitting("pizza music coffee owl", 3).len(), 3);
        let far = format!("{} owl", "z".repeat(START));
        assert!(fitting(&far, 3).is_empty(), "only the start of a long name");
    }

    #[test]
    fn emoji_newer_than_the_system_fonts_are_not_offered() {
        let cracking = emojis::get("🫫").unwrap(); // Unicode 18
        let melting = emojis::get("🫠").unwrap(); // Unicode 14
        assert!(!search("cracking", 10).contains(&cracking));
        assert!(search("melting", 10).contains(&melting));
        let smileys: Vec<_> = in_group(Group::SmileysAndEmotion).collect();
        assert!(!smileys.contains(&cracking));
        assert!(smileys.contains(&melting));
        assert_eq!(
            closed_shortcode_at(":pickle:", 8),
            None,
            "pickle is Unicode 18"
        );
    }

    #[test]
    fn flags_newer_than_the_windows_flags_font_are_not_offered_there() {
        // The Windows app draws flags in a bundled Twemoji 14 font, which has no Sark.
        let sark = emojis::get("🇨🇶").unwrap(); // Unicode 16
        let norway = emojis::get("🇳🇴").unwrap();
        let flags: Vec<_> = in_group(Group::Flags).collect();
        assert!(flags.contains(&norway));
        assert_eq!(flags.contains(&sark), !cfg!(windows));
        assert_eq!(search("sark", 10).contains(&sark), !cfg!(windows));
    }

    fn strs(found: &[&Emoji]) -> Vec<String> {
        found.iter().map(|e| e.as_str().to_owned()).collect()
    }

    #[test]
    fn an_exact_shortcode_comes_first_then_words_that_start_with_it() {
        let found = search("pizza", 5);
        assert_eq!(found[0].as_str(), "🍕");
        assert_eq!(search("smile", 1)[0].as_str(), "😄", "ahead of 😃 :smiley:");
        let hearts = strs(&search("heart", 40));
        assert!(hearts.contains(&"❤️".to_owned()), "{hearts:?}");
        assert!(search("  ", 5).is_empty());
        assert_eq!(search(":thumbsup:", 1)[0].as_str(), "👍", "colons ignored");
        assert!(search("zzzqqq", 5).is_empty());
    }

    #[test]
    fn matching_ignores_case_and_finds_name_words() {
        let found = strs(&search("Rocket", 3));
        assert_eq!(found.first().map(String::as_str), Some("🚀"));
    }

    #[test]
    fn the_shortcode_being_typed_is_found_before_the_cursor() {
        let text = "see you :piz";
        assert_eq!(shortcode_at(text, text.len()), Some((8..12, "piz")));
        assert_eq!(shortcode_at(":+1", 3), Some((0..3, "+1")));
        assert_eq!(shortcode_at("a :p", 4), None, "too short");
        assert_eq!(shortcode_at("time 10:30", 10), None, "not after a space");
        assert_eq!(shortcode_at("say :hi there", 13), None, "a space ends it");
        assert_eq!(shortcode_at("é :ok", 6), Some((3..6, "ok")), "byte offsets");
        assert_eq!(shortcode_at("x", 5), None, "cursor past the end");
    }

    #[test]
    fn a_closed_known_shortcode_becomes_its_emoji() {
        let text = "pizza :pizza:";
        let (range, emoji) = closed_shortcode_at(text, text.len()).unwrap();
        assert_eq!((range, emoji.as_str()), (6..13, "🍕"));
        assert!(closed_shortcode_at("x :notanemoji:", 14).is_none());
        assert!(
            closed_shortcode_at("x :pizza", 8).is_none(),
            "not closed yet"
        );
        assert!(closed_shortcode_at("10:30:", 6).is_none());
    }

    #[test]
    fn a_short_one_by_itself_is_its_emoji() {
        for (short, emoji) in SHORT {
            assert!(emojis::get(emoji).is_some_and(drawable), "{short}");
            for before in ["", "hi ", "hi\n", "`code` ", "```\ncode\n```\n"] {
                let text = format!("{before}{short}");
                let found = short_at(&text, text.len());
                assert_eq!(found, Some((before.len()..text.len(), emoji)), "{text}");
            }
        }
        assert_eq!(short_at("a <3 b", 4), Some((2..4, "❤️")), "among words");
    }

    #[test]
    fn what_only_looks_like_a_short_one_is_left_alone() {
        for text in [
            "(see page 8)",
            "http://",
            "List<3",
            "a:D",
            ":Done",
            "8)",
            ":/",
            "",
            "hi ",
            "hi:)",
            "(:)",
            ":))",
            "`:)",
            "`a :)",
            "`a` `b :)",
            "```\na :)",
        ] {
            assert_eq!(short_at(text, text.len()), None, "{text}");
        }
        assert_eq!(short_at(":Done", 2), None, "in the middle of a word");
        assert_eq!(short_at("`a :) b`", 5), None, "in code that's closed");
        assert_eq!(short_at("å", 1), None, "inside a letter");
        assert_eq!(short_at(":)", 9), None, "out of range");
    }

    #[test]
    fn a_tone_applies_where_the_emoji_has_tones() {
        let wave = emojis::get("👋").unwrap();
        assert_eq!(in_tone(wave, SkinTone::Dark).as_str(), "👋🏿");
        assert_eq!(in_tone(wave, SkinTone::Default).as_str(), "👋");
        let pizza = emojis::get("🍕").unwrap();
        assert_eq!(in_tone(pizza, SkinTone::Dark).as_str(), "🍕");
    }

    #[test]
    fn using_an_emoji_moves_it_to_the_front_and_the_list_is_capped() {
        let r = remember(&["👍".into(), "🎉".into()], "🎉");
        assert_eq!(r, vec!["🎉".to_owned(), "👍".to_owned()]);
        let many: Vec<String> = (0..RECENT_LIMIT).map(|i| i.to_string()).collect();
        let r = remember(&many, "new");
        assert_eq!(r.len(), RECENT_LIMIT);
        assert_eq!(r[0], "new");
        assert!(
            !r.contains(&(RECENT_LIMIT - 1).to_string()),
            "oldest fell off"
        );
    }
}
