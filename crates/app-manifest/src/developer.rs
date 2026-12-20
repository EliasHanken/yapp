//! Rules an instance applies to apps from developers who aren't its admins (ADR-0016's
//! 2026-12-20 amendment, Connect slice 1): their manifest ids start with their username,
//! and ids and names hold no reserved word. Here, beside the manifest's own rules, so the
//! app that suggests an id and the server that checks it agree.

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

/// The start of every manifest id a developer named `username` may register, before a
/// `.`: `alice` for `alice.dice`. A username may hold `_` and segments that start with a
/// digit, which ids can't, so each `_` becomes `-` and a segment that doesn't start with
/// a letter gets a `u` in front (`9lives` makes `u9lives`); the result always starts a
/// valid id.
pub fn id_prefix(username: &str) -> String {
    username
        .to_ascii_lowercase()
        .split('.')
        .map(|segment| {
            let segment = segment.replace('_', "-");
            let segment = segment.trim_end_matches('-');
            if segment.starts_with(|c: char| c.is_ascii_lowercase()) {
                segment.to_owned()
            } else {
                format!("u{segment}")
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// The part of `id` after its developer's prefix and the `.` that follows it, or `None`
/// if `id` doesn't start with `prefix.` ([`id_prefix`]).
pub fn after_prefix<'a>(id: &'a str, prefix: &str) -> Option<&'a str> {
    id.strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('.'))
        .filter(|rest| !rest.is_empty())
}

/// The first of [`RESERVED_WORDS`] that `text` holds, compared by [`skeleton`].
pub fn reserved_word_in(text: &str) -> Option<&'static str> {
    let folded = skeleton(text);
    RESERVED_WORDS
        .into_iter()
        .find(|word| folded.contains(&skeleton(word)))
}

/// `text` folded so lookalikes compare equal: lower case, accents and fullwidth forms
/// dropped, Cyrillic and Greek letters that look Latin made Latin, digits and symbols
/// that stand in for letters made those letters (`0` is `o`; `1`, `l`, `i` and `|` are
/// one letter), `rn` read as `m`, and everything but letters and digits left out (so
/// `y.a.p.p` is `yapp`).
pub fn skeleton(text: &str) -> String {
    let letters: String = text
        .chars()
        .flat_map(char::to_lowercase)
        .filter_map(fold_char)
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
        'і' | 'ї' => 'i',
        'ј' => 'j',
        'к' => 'k',
        'м' => 'm',
        'о' => 'o',
        'р' => 'p',
        'ԛ' => 'q',
        'ѕ' => 's',
        'т' => 't',
        'у' => 'y',
        'ԝ' => 'w',
        'х' => 'x',
        // Greek.
        'α' => 'a',
        'β' => 'b',
        'ε' => 'e',
        'η' => 'n',
        'ι' => 'i',
        'κ' => 'k',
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
    fn a_prefix_is_the_username_made_to_fit_an_id() {
        assert_eq!(id_prefix("alice"), "alice");
        assert_eq!(id_prefix("Bob_99"), "bob-99");
        assert_eq!(id_prefix("9lives"), "u9lives");
        assert_eq!(id_prefix("a.b"), "a.b");
        assert_eq!(id_prefix("a..b_"), "a.u.b");
        assert_eq!(id_prefix("x-"), "x");
        assert_eq!(id_prefix("_x"), "u-x");
        // Every username makes a prefix that starts a valid id.
        for name in [
            "alice", "bob_99", "9lives", "a.b", "a..b_", "x-", "_x", "--", "1.2",
        ] {
            let id = format!("{}.dice", id_prefix(name));
            assert!(ManifestId::parse(&id).is_ok(), "{name}: {id}");
        }
    }

    #[test]
    fn after_the_prefix_comes_a_dot_and_more() {
        assert_eq!(after_prefix("alice.dice", "alice"), Some("dice"));
        assert_eq!(after_prefix("alice.dice.v2", "alice"), Some("dice.v2"));
        assert_eq!(after_prefix("alicex.dice", "alice"), None, "another user's");
        assert_eq!(after_prefix("alice", "alice"), None);
        assert_eq!(after_prefix("com.alice.dice", "alice"), None);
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
        for text in ["dice", "Poll", "alice.poll", "happy", "weather-bot", "Mod"] {
            assert_eq!(reserved_word_in(text), None, "{text}");
        }
    }
}
