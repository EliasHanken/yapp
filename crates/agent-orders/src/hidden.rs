//! Characters that hide or turn text, so that the app can show or refuse them before somebody
//! signs a text that isn't what they see.

use yapp_domain::only_whats_drawn;

/// What a hidden character does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hides {
    /// Turns the direction of the text, so that it reads in another order than it's stored in.
    TurnsText,
    /// Takes no room: zero-width characters, joiners out of place, fillers, marks that draw
    /// nothing.
    NoWidth,
    /// A tag: these spell words that nobody sees but a program reads.
    Tag,
    /// A control character, or a line break other than the usual one.
    Control,
}

/// One hidden character in a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hidden {
    /// Where it begins, in bytes from the start of the text.
    pub at: usize,
    pub character: char,
    pub hides: Hides,
}

/// Every character in `text` that hides or turns text. Which ones do is
/// [`only_whats_drawn`]'s rule, the one for names: a joiner inside an emoji or between Persian
/// letters does visible work, and isn't named. Line breaks (`\n`, and `\r\n`) and tabs are part
/// of a message, so they aren't either.
///
/// Letters that look like others aren't found here.
pub fn hidden_characters(text: &str) -> Vec<Hidden> {
    let drawn = only_whats_drawn(text);
    let mut drawn = drawn.chars().peekable();
    let mut hidden = Vec::new();
    // What's drawn is the text with characters left out, so walking both finds which.
    for (at, character) in text.char_indices() {
        if drawn.next_if_eq(&character).is_some() {
            continue;
        }
        let breaks_a_line = character == '\r' && text[at..].starts_with("\r\n");
        if breaks_a_line || matches!(character, '\n' | '\t') {
            continue;
        }
        hidden.push(Hidden {
            at,
            character,
            hides: what_it_hides(character),
        });
    }
    hidden
}

fn what_it_hides(character: char) -> Hides {
    match character {
        '\u{061C}'
        | '\u{200E}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2066}'..='\u{2069}' => Hides::TurnsText,
        '\u{E0000}'..='\u{E007F}' => Hides::Tag,
        '\u{2028}'..='\u{2029}' => Hides::Control,
        _ if character.is_control() => Hides::Control,
        _ => Hides::NoWidth,
    }
}
