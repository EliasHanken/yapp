//! A username made from the name someone gave, so joining doesn't ask for one: "Ida
//! Berg" is offered `idaberg`, and can change it.

use yapp_domain::Username;

/// The longest username suggested: easier to type after an `@` than the most a username
/// may be.
const MAX_CHARS: usize = 20;

/// The username `name` suggests: its letters and digits, small and without accents.
/// `None` when too few are left, as for a name in another script: then only they can say
/// how it's written.
pub(super) fn suggested(name: &str) -> Option<String> {
    let plain: String = name
        .chars()
        .flat_map(char::to_lowercase)
        .flat_map(|c| {
            plain(c)
                .chars()
                .chain(c.is_ascii_alphanumeric().then_some(c))
        })
        .take(MAX_CHARS)
        .collect();
    let username = Username::parse(&plain).ok()?;
    Some(username.as_str().to_owned())
}

/// The plain letters for an accented Latin one; nothing for any other character.
fn plain(c: char) -> &'static str {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
        'þ' => "th",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_a_username_people_can_type() {
        for (name, username) in [
            ("Ida Berg", "idaberg"),
            ("  Bjørn-Åge  Sæther ", "bjornagesaether"),
            ("José Núñez", "josenunez"),
            ("Weiß 99", "weiss99"),
            ("Renée 🎲 O'Hara", "reneeohara"),
        ] {
            assert_eq!(suggested(name).as_deref(), Some(username), "{name}");
        }
    }

    #[test]
    fn a_long_name_is_cut_and_one_with_no_latin_letters_suggests_nothing() {
        let long = suggested("Maximiliana Konstantinopoulou").expect("a username");
        assert_eq!(long, "maximilianakonstanti");
        for name in ["", "J", "李小龍", "🎲🎲", "Мария"] {
            assert_eq!(suggested(name), None, "{name}");
        }
    }
}
