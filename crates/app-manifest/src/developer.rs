//! Rules an instance applies to apps from developers who aren't its admins (ADR-0016's
//! 2026-12-20 amendment, Connect slice 1): the first part of their manifest ids is their
//! username, and ids and names hold no reserved word. Here, beside the manifest's own rules, so the
//! app that suggests an id and the server that checks it agree.

use unicode_normalization::UnicodeNormalization as _;

/// Words a non-admin's app id or name can't hold, so no stranger's app passes for YAPP,
/// the server's staff or its moderators. Matched after [`skeleton`], anywhere in the
/// text. A list, not a guarantee: the Bot badge and the "made by" line on a shared app
/// are what tell a lookalike apart.
pub const RESERVED_WORDS: [&str; 8] = [
    "yapp",
    "official",
    "admin",
    "system",
    "support",
    "security",
    "staff",
    "moderator",
];

/// A username that can't start an app id as it is ([`id_prefix`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoPrefix;

impl std::fmt::Display for NoPrefix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "your username can't start an app id, which takes lowercase letters, digits \
             and `-`, starting with a letter and not ending with `-`: change your username, \
             or ask an instance admin to register the app",
        )
    }
}

/// The first part of every manifest id a developer named `username` may register:
/// their username itself, `alice` for `alice.dice` or `alice.games.dice`. Only a
/// username that is one valid part of an id as it is: never rewritten, since a rewrite
/// could give two people one prefix (`a_b` and `a-b` both as `a-b`), and never with a
/// dot, which would put one person's ids inside another's (`a.b.dice` under `a`).
/// Usernames are unique, so each prefix is one person's.
pub fn id_prefix(username: &str) -> Result<&str, NoPrefix> {
    let fits = username.starts_with(|c: char| c.is_ascii_lowercase())
        && !username.ends_with('-')
        && username
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if fits { Ok(username) } else { Err(NoPrefix) }
}

/// The part of `id` after its developer's prefix and the `.` that follows it, or `None`
/// if `id`'s first part isn't `prefix` ([`id_prefix`], which holds no dot).
pub fn after_prefix<'a>(id: &'a str, prefix: &str) -> Option<&'a str> {
    id.strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('.'))
        .filter(|rest| !rest.is_empty())
}

/// The first of [`RESERVED_WORDS`] that `text` holds, compared by [`skeleton`]. A
/// letter the fold doesn't name ([`UNNAMED`]) may be any letter, so a lookalike it
/// doesn't know can't hide a word; but a match may stand on such letters for at most
/// half of the word's, so ordinary Greek and Cyrillic words (`Шлюз`, all unnamed)
/// don't read as every word.
pub fn reserved_word_in(text: &str) -> Option<&'static str> {
    RESERVED_WORDS.into_iter().find(|word| holds(text, word))
}

/// Whether `text` holds `word`, or something that reads like it, compared as
/// [`reserved_word_in`] says.
pub fn holds(text: &str, word: &str) -> bool {
    let folded: Vec<char> = skeleton(text).chars().collect();
    let word: Vec<char> = skeleton(word).chars().collect();
    !word.is_empty()
        && folded.windows(word.len()).any(|window| {
            let unnamed = window.iter().filter(|&&c| c == UNNAMED).count();
            unnamed * 2 <= word.len()
                && window
                    .iter()
                    .zip(&word)
                    .all(|(&c, &w)| c == w || c == UNNAMED)
        })
}

/// In a [`skeleton`], a letter the fold doesn't name: it may stand for any letter.
pub const UNNAMED: char = '?';

/// A letter in `text` that [`skeleton`] can't judge: one that it neither folds to Latin
/// nor knows as plain Greek or Cyrillic (U+0370 to U+04FF). Greek and Cyrillic letters
/// it doesn't name match any letter ([`reserved_word_in`]); a lookalike from another
/// script (Armenian `օ` for `o`) could be any of many, so a name holding one is refused
/// for developers who aren't instance admins, until the fold knows more scripts. Digits, spaces, punctuation,
/// symbols and emoji aren't letters, and are dropped as before.
pub fn unsupported_letter(text: &str) -> Option<char> {
    text.chars().find(|&c| {
        c.is_alphabetic()
            && c.to_lowercase()
                .any(|l| fold_char(l).is_none() && !matches!(u32::from(l), 0x0370..=0x04FF))
    })
}

/// `text` folded so lookalikes compare equal: letters in another style made plain
/// (mathematical bold, circled, fullwidth: NFKC, as the word filter does), lower case,
/// accents dropped, Cyrillic and Greek letters that look Latin made Latin, digits and symbols
/// that stand in for letters made those letters (`0` is `o`; `1`, `l`, `i` and `|` are
/// one letter), `rn` read as `m`, and everything but letters and digits left out (so
/// `y.a.p.p` is `yapp`). Any other letter becomes [`UNNAMED`], never dropped: it may be
/// a lookalike the fold doesn't know.
pub fn skeleton(text: &str) -> String {
    let letters: String = text
        .nfkc()
        .flat_map(char::to_lowercase)
        .filter_map(|c| fold_char(c).or_else(|| c.is_alphabetic().then_some(UNNAMED)))
        .collect();
    letters.replace("rn", "m").replace("vv", "w")
}

/// One lower-case character as the Latin letter or digit it looks like, if any.
fn fold_char(c: char) -> Option<char> {
    // Fullwidth ASCII (`ａ`, `１`) is ASCII shifted up.
    let c = match u32::from(c) {
        0xFF01..=0xFF5E => char::from_u32(u32::from(c) - 0xFEE0)?.to_ascii_lowercase(),
        _ => c,
    };
    let latin = match c {
        'a'..='z' => c,
        '0' => 'o',
        '1' | '!' | '|' => 'l',
        '3' => 'e',
        '4' | '@' => 'a',
        '5' | '$' => 's',
        '7' | '+' => 't',
        '2' | '6' | '8' | '9' => c,
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
        'ñ' | 'ń' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
        'ś' | 'š' => 's',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
        'ý' | 'ÿ' => 'y',
        // Cyrillic.
        'а' => 'a',
        'в' => 'b',
        'с' => 'c',
        'ԁ' => 'd',
        'е' | 'ё' => 'e',
        'н' | 'һ' => 'h',
        'і' | 'ї' | 'ӏ' => 'i',
        'ј' => 'j',
        'к' => 'k',
        'м' => 'm',
        'о' => 'o',
        'р' => 'p',
        'ԛ' => 'q',
        'ѕ' => 's',
        'т' => 't',
        'у' | 'ү' => 'y',
        'ѵ' => 'v',
        'ԝ' => 'w',
        'х' => 'x',
        // Greek.
        'α' => 'a',
        'β' => 'b',
        'ε' => 'e',
        'η' => 'n',
        'ι' => 'i',
        'κ' => 'k',
        'ϲ' => 'c',
        'ϳ' => 'j',
        'ν' => 'v',
        'ο' => 'o',
        'ρ' => 'p',
        'τ' => 't',
        'υ' => 'u',
        'χ' => 'x',
        _ => return None,
    };
    // `i` and `l` (and `1`, `!`, `|`) are one letter: a capital I and a small l look
    // alike in many fonts.
    Some(if latin == 'i' { 'l' } else { latin })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ManifestId;

    #[test]
    fn a_prefix_is_the_username_itself_as_one_part_of_an_id() {
        assert_eq!(id_prefix("alice"), Ok("alice"));
        assert_eq!(id_prefix("bob-99"), Ok("bob-99"));
        let made = format!("{}.dice", id_prefix("bob-99").unwrap());
        assert!(ManifestId::parse(&made).is_ok());
    }

    /// A username that would have to be rewritten to start an id is refused, never
    /// rewritten: a rewrite could give two people one prefix (`a_b` and `a-b`, `x-` and
    /// `x`), and a dot would nest one person's ids inside another's (`a.b` under `a`).
    #[test]
    fn usernames_that_would_collide_or_nest_make_no_prefix() {
        for username in ["a_b", "x-", "9lives", "a.b", "-x", "_x", "a..b"] {
            assert_eq!(id_prefix(username), Err(NoPrefix), "{username}");
        }
        // So of each colliding pair, at most one has a prefix, and it's theirs alone.
        for (refused, kept) in [("a_b", "a-b"), ("x-", "x"), ("a.b", "a")] {
            assert!(id_prefix(refused).is_err());
            assert_eq!(id_prefix(kept), Ok(kept));
        }
        // `a`'s ids may have more parts; no other username can claim `a.b`.
        assert_eq!(after_prefix("a.b.dice", "a"), Some("b.dice"));
    }

    #[test]
    fn after_the_prefix_comes_a_dot_and_more() {
        assert_eq!(after_prefix("alice.dice", "alice"), Some("dice"));
        assert_eq!(after_prefix("alice.dice.v2", "alice"), Some("dice.v2"));
        assert_eq!(after_prefix("alicex.dice", "alice"), None, "another user's");
        assert_eq!(after_prefix("alice", "alice"), None);
        assert_eq!(after_prefix("com.alice.dice", "alice"), None);
    }

    /// The fold can't know every script's lookalikes: a name with a letter from a script
    /// it doesn't cover is refused outright (fail closed).
    #[test]
    fn letters_the_fold_doesnt_know_are_named() {
        // Armenian `օ` (U+0585) looks like `o`. Unnamed, it may be any letter, so it
        // can't hide `official`; and its script is refused anyway.
        assert_eq!(reserved_word_in("\u{585}fficial"), Some("official"));
        assert_eq!(unsupported_letter("\u{585}fficial"), Some('\u{585}'));
        for text in ["日本語", "サイコロ", "𝐘𝐀𝐏𝐏", "ł", "Ꭺdmin"] {
            assert!(unsupported_letter(text).is_some(), "{text}");
        }
        // Latin, Greek and Cyrillic letters, digits, spaces, emoji, punctuation and
        // fullwidth forms are fine, folded or dropped as before.
        for text in [
            "Dice 🎲!",
            "Poll: v2 (beta)",
            "Café",
            "Жук",
            "λ-calc",
            "ｄｉｃｅ",
            "Dé à 6",
        ] {
            assert_eq!(unsupported_letter(text), None, "{text}");
        }
    }

    #[test]
    fn reserved_words_are_found_behind_lookalikes() {
        for text in [
            "yapp",
            "YAPP Helper",
            "y.a.p.p",
            "y4pp",
            "Official Poll",
            "0fficia1",
            "adm1n",
            "adrnin",
            "Аdmin", // a Cyrillic А
            "ѕupport",
            "ｓｔａｆｆ",
            "Moderator",
            "sécurity",
            "the-system",
        ] {
            assert!(reserved_word_in(text).is_some(), "{text}");
        }
        assert_eq!(reserved_word_in("adm1n"), Some("admin"));
        // Greek and Cyrillic lookalikes: named in the fold...
        assert_eq!(reserved_word_in("үapp"), Some("yapp"), "U+04AF for y");
        assert_eq!(
            reserved_word_in("offiϲiaӏ"),
            Some("official"),
            "U+03F2, U+04CF"
        );
        assert_eq!(
            skeleton("ϳѵ"),
            "jv",
            "U+03F3, U+0475: no reserved word has j or v"
        );
        // ...or not: a letter the fold doesn't name may be any letter, so it can't hide
        // one; a match stands on such letters for at most half its own.
        assert_eq!(reserved_word_in("үӓрр"), Some("yapp"), "U+04D3 unnamed");
        assert_eq!(reserved_word_in("staфf"), Some("staff"));
        assert_eq!(reserved_word_in("ӓdmіn"), Some("admin"));

        for text in [
            "dice",
            "Poll",
            "alice.poll",
            "happy",
            "weather-bot",
            "Mod",
            "Шлюз",
            "Жук",
            "Привет",
            "Москва",
            "Ζεύς",
            "Кубик",
        ] {
            assert_eq!(reserved_word_in(text), None, "{text}");
        }
    }
}
