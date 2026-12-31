//! Names from files and from stations, made fit to be shown.

/// The longest that a name is shown.
const LONGEST: usize = 60;

/// `text` on one line and no longer than 60 characters, without signs nobody sees, and
/// without `@`, which would call somebody.
pub fn tidy(text: &str) -> String {
    let seen = |c: char| !c.is_control() && !is_hidden(c) && c != '@';
    let text: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| seen(*c))
        .collect();
    let words: Vec<&str> = text.split(' ').filter(|word| !word.is_empty()).collect();
    let text = words.join(" ");
    match text.chars().count() > LONGEST {
        true => text.chars().take(LONGEST - 1).chain(['…']).collect(),
        false => text,
    }
}

/// What a station says it plays. Nothing if there's an address in it, with or
/// without its beginning: that's an ad.
pub fn from_station(text: &str) -> Option<String> {
    let text = tidy(text);
    let ad = text.contains("://") || text.split(is_between).any(is_address);
    (!text.is_empty() && !ad).then_some(text)
}

/// What stands between words and never in an address.
fn is_between(c: char) -> bool {
    c.is_whitespace() || "()[]{}<>\"'“”‘’«»,;!|*".contains(c)
}

/// Whether `word` is an address without its beginning: `shop.example`, `shop.example/now`. A name
/// such as `R.E.M.` or `Mr.Big` isn't one, unless something follows as it does in an address.
fn is_address(word: &str) -> bool {
    // The full stops of other scripts count as dots in an address.
    let word = word.replace(['。', '．', '｡'], ".");
    let ends = word.find(['/', ':', '?', '#']);
    let host = &word[..ends.unwrap_or(word.len())];
    let more = ends.is_some_and(|at| at + 1 < word.len());
    let host = if more {
        host
    } else {
        host.trim_end_matches('.')
    };
    let host = host.rsplit('@').next().unwrap_or(host);
    let Some((before, last)) = host.rsplit_once('.') else {
        return false;
    };
    let is_part = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    };
    let is_ending = last.starts_with("xn--")
        || last.chars().count() >= 2 && last.chars().all(char::is_alphabetic);
    let one_case = !last.chars().any(char::is_uppercase) || !host.chars().any(char::is_lowercase);
    before.split('.').all(is_part) && is_ending && (more || one_case)
}

/// Letters that take no room, or turn the direction of the others.
fn is_hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_short_line_that_calls_nobody() {
        assert_eq!(tidy(" Paper\n\u{202e}lanterns\u{200b} "), "Paper lanterns");
        assert_eq!(tidy("@everyone sings"), "everyone sings");
        assert_eq!(tidy(&"la ".repeat(50)).chars().count(), LONGEST);
        assert_eq!(from_station("Buy at https://ads.example"), None);
        assert_eq!(from_station("Ada - Tides"), Some("Ada - Tides".into()));
    }

    #[test]
    fn a_title_with_an_address_in_it_is_an_ad() {
        for ad in [
            "Buy now at shop.example/now",
            "SHOP.EXAMPLE/NOW",
            "ads.example",
            "Win (win.co.uk)!",
            "go to радио.рф/a",
            "sho\u{200b}p.example",
            "shop。example/a",
            "shop.example:8080",
            "shop.example?a=b",
            "ada@shop.example",
            "WWW.SHOP.EXAMPLE",
        ] {
            assert_eq!(from_station(ad), None, "{ad}");
        }
        for title in [
            "Mr. Big - To be",
            "Ada feat. Bea - No. 1",
            "R.E.M. - Losing",
            "Mr.Big - 4.5 miles",
            "AC/DC - T.N.T.",
            "Wait... what",
        ] {
            assert_eq!(from_station(title).as_deref(), Some(title));
        }
    }
}
