//! Which characters are named as hiding or turning text.

use yapp_agent_orders::{Hides, hidden_characters};

fn found(text: &str) -> Vec<(usize, char, Hides)> {
    hidden_characters(text)
        .into_iter()
        .map(|hidden| (hidden.at, hidden.character, hidden.hides))
        .collect()
}

#[test]
fn ordinary_messages_have_none() {
    for text in [
        "",
        "Fix the login page, please.",
        "Two lines\nand a\ttab\r\nand Windows's line break",
        "Ærlig talt: 5 €, 日本語, العربية, עברית",
        "👨‍👩‍👧 🏳️‍🌈 ❤️ 1️⃣ \u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
        // The non-joiner does visible work in Persian.
        "می\u{200C}خواهم",
    ] {
        assert!(found(text).is_empty(), "{text:?}");
    }
}

#[test]
fn each_way_to_hide_or_turn_text_is_named_with_its_place() {
    assert_eq!(
        found("a\u{202E}b\u{2066}c\u{200F}"),
        [
            (1, '\u{202E}', Hides::TurnsText),
            (5, '\u{2066}', Hides::TurnsText),
            (9, '\u{200F}', Hides::TurnsText),
        ]
    );
    assert_eq!(
        found("é\u{200B}\u{FEFF}x\u{200D}y\u{3164}"),
        [
            (2, '\u{200B}', Hides::NoWidth),
            (5, '\u{FEFF}', Hides::NoWidth),
            (9, '\u{200D}', Hides::NoWidth),
            (13, '\u{3164}', Hides::NoWidth),
        ]
    );
    assert_eq!(
        found("ok\u{E0072}\u{E006D}"),
        [(2, '\u{E0072}', Hides::Tag), (6, '\u{E006D}', Hides::Tag),]
    );
    assert_eq!(
        found("a\u{1B}b\rc\u{2028}"),
        [
            (1, '\u{1B}', Hides::Control),
            (3, '\r', Hides::Control),
            (5, '\u{2028}', Hides::Control),
        ]
    );
}

#[test]
fn a_row_of_selectors_that_could_carry_words_is_named() {
    // The first one belongs to the emoji.
    let selectors = found("❤\u{FE0F}\u{FE01}\u{E0101}");
    assert_eq!(
        selectors,
        [
            (6, '\u{FE01}', Hides::NoWidth),
            (9, '\u{E0101}', Hides::NoWidth),
        ]
    );
}
