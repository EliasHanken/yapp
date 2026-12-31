//! Words that may leave this computer for a page. There's one way to get a [`Checked`]: what nobody
//! sees is taken out, and what's left is looked at for tokens. So the words that go out are the very
//! ones that were looked at, and what puts words into a page asks for this type, not for a `&str`.

use std::ops::Deref;

use crate::marks::seen;
use crate::tokens;

pub const HELD_BACK: &str = "This was held back and not sent: something in it looks like a token or a \
    password. Say it without.";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked(String);

impl Checked {
    /// `text` without what nobody sees and without spaces around it, unless something in it looks
    /// like a token or is one of `secrets`. Otherwise why not, for the AI.
    pub fn new(text: &str, secrets: &[String]) -> Result<Checked, String> {
        let text = seen(text).trim().to_owned();
        match looks_like_a_token(&text, secrets) {
            true => Err(HELD_BACK.to_owned()),
            false => Ok(Checked(text)),
        }
    }
}

impl Deref for Checked {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

pub fn looks_like_a_token(text: &str, secrets: &[String]) -> bool {
    let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
    tokens::looks_like_one(text, &known)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_looked_at_is_what_goes_out() {
        let secrets = ["th3-secret".to_owned()];
        let checked = |text: &str| Checked::new(text, &secrets);
        assert_eq!(&*checked(" a\u{200b}b\u{202e}\tc \n").unwrap(), "ab\tc");
        assert_eq!(&*checked("❤\u{fe0f}").unwrap(), "❤\u{fe0f}");
        for hidden in [
            "",
            "\u{200b}",
            "\u{ad}",
            "\u{2060}",
            "\u{200d}",
            "\u{fe0f}",
            "\u{e0041}",
        ] {
            for one in [
                format!("ghp_T3st0nly{hidden}N0tReal42q8Zr"),
                format!("g{hidden}hp_T3st0nlyN0tReal42q8Zr"),
                format!("It's th3-se{hidden}cret."),
            ] {
                assert_eq!(checked(&one), Err(HELD_BACK.to_owned()), "{one:?}");
            }
        }
    }
}
