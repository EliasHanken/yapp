//! Names that could be taken for one of a few others: written in another alphabet's letters
//! that look the same, in wide or decorated ones, with accents, or with digits and signs for
//! letters.
//!
//! It knows the letters of the names it's used for (the built-in roles'), not every script,
//! and only how a name looks. It doesn't catch another word for the same ("Administrator",
//! "Mods", "Boss"), a name with something added ("Admins", "Admin 2"), a picture beside it,
//! rarer lookalikes, or two names of people's own that look alike.

/// Whether `name` looks like one of `names`, which are in plain lower-case letters.
pub(crate) fn looks_like_any(name: &str, names: &[&str]) -> bool {
    // A sign stands for a letter ("Adm!n") or is there for show ("Admin!").
    [true, false].into_iter().any(|signs| {
        let seen = as_seen(name, signs);
        names.iter().any(|n| as_seen(n, signs) == seen)
    })
}

/// `name` as plain letters that look like it, what's between them left out.
fn as_seen(name: &str, signs: bool) -> String {
    let letters: String = name.chars().filter_map(|c| letter(c, signs)).collect();
    // Two letters that read as one, once they're all plain.
    letters.replace("rn", "m").replace("vv", "w")
}

/// The plain letter `c` looks like, or itself; `None` for what isn't read as a letter.
fn letter(c: char, signs: bool) -> Option<char> {
    let plain = undecorated(c);
    // Capitals that look like another letter than their small ones do.
    let plain = match plain {
        'Ν' => 'n',
        'Υ' => 'y',
        'Η' => 'h',
        c => c.to_lowercase().next().unwrap_or(c),
    };
    let seen = match plain {
        'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ạ' | 'ả' | 'а' | 'α' | 'ɑ' | 'ᴀ' | '4' => {
            'a'
        }
        'в' | 'β' | 'ь' | 'ʙ' | 'ḅ' => 'b',
        'ď' | 'đ' | 'ԁ' | 'δ' | 'ᴅ' | 'ḍ' | 'ⅾ' => 'd',
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ẹ' | 'е' | 'ё' | 'є' | 'ε' | 'ɛ' | 'ᴇ' | '3' => {
            'e'
        }
        'ì'..='ï'
        | 'ĩ'
        | 'ī'
        | 'ĭ'
        | 'į'
        | 'ı'
        | 'ị'
        | 'і'
        | 'ї'
        | 'ι'
        | 'ɪ'
        | 'ⅰ'
        | 'l'
        | 'ⅼ'
        | 'ӏ'
        | '1' => 'i',
        'м' | 'μ' | 'ᴍ' | 'ṃ' | 'ⅿ' => 'm',
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ṇ' | 'п' | 'η' | 'ո' | 'ɴ' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ọ' | 'о' | 'ο' | 'օ' | 'ᴏ' | '0' => 'o',
        'ŕ' | 'ŗ' | 'ř' | 'г' | 'я' | 'ʀ' => 'r',
        'ţ' | 'ť' | 'ŧ' | 'ț' | 'т' | 'τ' | 'ᴛ' => 't',
        'ν' | 'υ' | 'ѵ' | 'ᴠ' | 'ⅴ' => 'v',
        'ŵ' | 'ԝ' | 'ѡ' | 'ω' | 'ա' | 'ᴡ' => 'w',
        'ý' | 'ÿ' | 'ŷ' | 'у' | 'ү' | 'ʏ' => 'y',
        '@' if signs => 'a',
        '€' if signs => 'e',
        '!' | '|' | '¡' if signs => 'i',
        c => c,
    };
    seen.is_alphanumeric().then_some(seen)
}

/// `c` without its width, circle, box or style: ａ, ⓐ, 🅰 and 𝐚 are all "a".
fn undecorated(c: char) -> char {
    /// The `n`th of `letters`, which start over.
    fn nth(letters: &[u8], n: u32) -> char {
        let n = usize::try_from(n).unwrap_or_default();
        char::from(letters[n % letters.len()])
    }
    const SMALL: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
    const DIGITS: &[u8] = b"0123456789";
    let code = u32::from(c);
    match code {
        // Wide forms sit in the order of ASCII.
        0xFF01..=0xFF5E => char::from_u32(code - 0xFEE0).unwrap_or(c),
        // Bold, italic, script and so on: capitals, then small ones, then the next style.
        0x1D400..=0x1D6A3 => nth(SMALL, code - 0x1D400),
        0x1D7CE..=0x1D7FF => nth(DIGITS, code - 0x1D7CE),
        // In parentheses, and circled.
        0x249C..=0x24B5 => nth(SMALL, code - 0x249C),
        0x24B6..=0x24E9 => nth(SMALL, code - 0x24B6),
        // In boxes and discs, and those flags are made of.
        0x1F130..=0x1F149 => nth(SMALL, code - 0x1F130),
        0x1F150..=0x1F169 => nth(SMALL, code - 0x1F150),
        0x1F170..=0x1F189 => nth(SMALL, code - 0x1F170),
        0x1F1E6..=0x1F1FF => nth(SMALL, code - 0x1F1E6),
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &["owner", "admin", "moderator", "member", "everyone"];

    #[test]
    fn a_name_that_looks_the_same_is_the_same() {
        for name in [
            "Admin",
            "«ADMIN»",
            "Admin!",
            "A d m i n",
            "Аdmin", // a Cyrillic А
            "Αdmin", // a Greek one
            "Ａｄｍｉｎ",
            "𝐀𝐝𝐦𝐢𝐧",
            "𝓐𝓭𝓶𝓲𝓷",
            "ⓐⓓⓜⓘⓝ",
            "🅰🅳🅼🅸🅽",
            "Ädmin",
            "A\u{301}dmin",
            "Adm1n",
            "@dmin",
            "Adm!n",
            "Adrnin",
            "AdmIn",
            "Admln",
            "ОWΝER", // a Cyrillic О and a Greek Ν
            "0wner",
            "Ovvner",
            "Mоderаtor",
            "M0derat0r",
            "Мember",
            "Ενεryone",
            "ᴇᴠᴇʀʏᴏɴᴇ",
        ] {
            assert!(looks_like_any(name, NAMES), "{name:?}");
        }
    }

    #[test]
    fn a_name_of_its_own_is_left_alone() {
        for name in [
            "Admins",
            "Admin 2",
            "Raid team",
            "Own era",
            "Administrator",
            "Модератор",
            "Участники",
            "メンバー",
            "🎲",
            "Members",
            "Mentor",
            "Remember",
            "",
        ] {
            assert!(!looks_like_any(name, NAMES), "{name:?}");
        }
    }
}
